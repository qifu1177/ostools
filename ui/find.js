'use strict';
// Suche (und Ersetzen im Textfeld) in der Vorschau: markiert Treffer in der Markdown-Ansicht oder, beim Textfeld, in einer deckungsgleichen Kopie dahinter.
window.createFind = (body, area) => {
  const MAX_HITS = 2000; // Mehr Markierungen würden die Oberfläche ausbremsen.
  let wanted = false; // Leiste vom Benutzer geöffnet
  let hits = [];
  let cur = -1;
  let box = null;     // Element mit den Markierungen

  const input = h('input', { type: 'search', spellcheck: 'false', 'data-i18n-placeholder': 'preview.search', 'data-i18n-aria': 'preview.search', oninput: () => run(0) });
  const count = h('span', { class: 'find-count', role: 'status' });
  const prev = iconBtn('up', 'preview.findPrev', () => show(cur - 1), 'ib');
  const next = iconBtn('down', 'preview.findNext', () => show(cur + 1), 'ib');
  const into = h('input', { type: 'text', spellcheck: 'false', 'data-i18n-placeholder': 'preview.replaceWith', 'data-i18n-aria': 'preview.replaceWith' });
  const swap = h('div', { class: 'preview-replace' }, into,
    iconBtn('replace', 'preview.replace', () => replaceOne(), 'ib'),
    iconBtn('replaceAll', 'preview.replaceAll', () => replaceAll(), 'ib'));
  const bar = h('div', { class: 'preview-find', role: 'search', hidden: true }, input, count, prev, next, iconBtn('close', 'preview.findClose', () => close(), 'ib'), swap);
  const button = iconBtn('search', 'preview.search', () => open(), 'ib');

  const view = () => body.querySelector('.markdown');
  const supported = () => area.isConnected || view() !== null;
  const pattern = () => new RegExp(input.value.replace(/[.*+?^${}()|[\]\\]/g, '\\$&'), 'giu');

  function clear() {
    if (box?.classList.contains('find-mirror')) box.remove();
    else if (box) { box.querySelectorAll('mark.find-hit').forEach((m) => m.replaceWith(m.textContent)); box.normalize(); }
    box = null; hits = []; cur = -1;
  }

  // Treffer, die über mehrere Textknoten reichen (etwa halb fett), werden nicht gefunden.
  function markAll(root, pattern) {
    const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
    const nodes = [];
    while (walker.nextNode()) nodes.push(walker.currentNode);
    const found = [];
    for (const node of nodes) {
      const text = node.data;
      const parts = [];
      let end = 0;
      for (const m of text.matchAll(pattern)) {
        if (found.length >= MAX_HITS) break;
        const mark = h('mark', { class: 'find-hit' }, m[0]);
        parts.push(text.slice(end, m.index), mark);
        found.push(mark);
        end = m.index + m[0].length;
      }
      if (parts.length) node.replaceWith(...parts, text.slice(end));
    }
    return found;
  }

  // Die Kopie ist so breit wie der Textbereich ohne Bildlaufleiste, damit beide gleich umbrechen.
  function fit() {
    if (!box?.classList.contains('find-mirror')) return;
    box.style.width = `${area.clientWidth}px`;
    box.scrollTop = area.scrollTop;
  }

  function show(i, scroll = true) {
    if (!hits.length) return;
    hits[cur]?.classList.remove('current');
    cur = (i + hits.length) % hits.length;
    const hit = hits[cur];
    hit.classList.add('current');
    if (!scroll) fit();
    else if (box.classList.contains('find-mirror')) {
      area.scrollTop = box.scrollTop + hit.getBoundingClientRect().top - box.getBoundingClientRect().top - box.clientHeight / 2;
      fit();
    } else hit.scrollIntoView({ block: 'nearest' });
    count.textContent = `${cur + 1}/${hits.length}${hits.length >= MAX_HITS ? '+' : ''}`;
  }

  // Sucht neu und springt zum Treffer mit der Nummer `at`.
  function run(at, scroll = true) {
    clear();
    count.textContent = '';
    swap.hidden = !area.isConnected; // Die Markdown-Ansicht ist nur zum Lesen.
    if (bar.hidden || !input.value) return;
    if (area.isConnected) {
      box = h('div', { class: 'find-mirror', 'aria-hidden': 'true' }, `${area.value}\n\u200b`);
      body.prepend(box); fit();
    } else box = view();
    hits = markAll(box, pattern());
    if (hits.length) show(Math.min(Math.max(at, 0), hits.length - 1), scroll); else count.textContent = '0/0';
  }

  // Über execCommand bleibt die Änderung mit Rückgängig (Strg/Cmd+Z im Textfeld) umkehrbar.
  function insert(start, end, text) {
    const back = document.activeElement;
    area.focus();
    area.setSelectionRange(start, end);
    if (!document.execCommand(text ? 'insertText' : 'delete', false, text)) {
      area.setRangeText(text, start, end, 'end');
      area.dispatchEvent(new Event('input'));
    }
    back?.focus();
  }

  // Ersetzt den markierten Treffer und springt zum nächsten dahinter.
  function replaceOne() {
    if (!area.isConnected || !hits.length) return;
    const m = [...area.value.matchAll(pattern())][cur];
    const end = m.index + into.value.length;
    insert(m.index, m.index + m[0].length, into.value);
    const next = [...area.value.matchAll(pattern())].findIndex((x) => x.index >= end);
    show(Math.max(next, 0));
  }

  // Ersetzt alle Treffer, auch die über der Markierungsgrenze, in einem Schritt.
  function replaceAll() {
    if (!area.isConnected || !input.value) return;
    const text = area.value;
    const all = [...text.matchAll(pattern())];
    if (!all.length) return;
    const start = all[0].index;
    const last = all[all.length - 1];
    const end = last.index + last[0].length;
    const scroll = area.scrollTop;
    insert(start, end, text.slice(start, end).replace(pattern(), () => into.value));
    area.scrollTop = scroll;
    toast(tr('preview.replaced', all.length));
  }

  // Nach jedem Wechsel des Inhalts aufrufen.
  function refresh() {
    button.hidden = !supported();
    bar.hidden = !wanted || !supported();
    run(cur);
  }

  function open() {
    if (!supported()) return;
    wanted = true; bar.hidden = false;
    run(cur);
    input.focus(); input.select();
  }

  function close() {
    wanted = false; bar.hidden = true; clear();
    body.querySelector('textarea, .markdown')?.focus();
  }

  input.addEventListener('keydown', (e) => {
    if (e.key !== 'Enter' || e.isComposing) return;
    e.preventDefault(); show(cur + (e.shiftKey ? -1 : 1));
  });
  into.addEventListener('keydown', (e) => {
    if (e.key !== 'Enter' || e.isComposing) return;
    e.preventDefault(); replaceOne();
  });
  area.addEventListener('input', () => run(cur, false)); // Beim Tippen nicht wegspringen.
  area.addEventListener('scroll', fit);
  new ResizeObserver(fit).observe(area);

  return { bar, button, open, close, refresh, isOpen: () => !bar.hidden };
};
