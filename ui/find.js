'use strict';
// Suche (und Ersetzen im Textfeld) in der Vorschau: markiert Treffer in der Markdown-Ansicht oder, beim Textfeld, in einer deckungsgleichen Kopie dahinter.
window.createFind = (body, area) => {
  const MAX_HITS = 2000; // Mehr Markierungen würden die Oberfläche ausbremsen.
  const MAX_UNDOABLE = 20000; // execCommand braucht für größere Einfügungen in WebKit viele Sekunden.
  const BIG = 1 << 20; // Ab dieser Länge wird beim Tippen erst nach einer Pause neu gesucht.
  let pending = 0;
  let wanted = false; // Leiste vom Benutzer geöffnet
  let hits = [];
  let cur = -1;
  let box = null;     // Element mit den Markierungen
  let regex = false;  // Die Eingabe ist ein regulärer Ausdruck.

  const input = h('input', { type: 'search', spellcheck: 'false', 'data-i18n-placeholder': 'preview.search', 'data-i18n-aria': 'preview.search', oninput: () => run(0) });
  const count = h('span', { class: 'find-count', role: 'status' });
  const prev = iconBtn('up', 'preview.findPrev', () => show(cur - 1), 'ib');
  const next = iconBtn('down', 'preview.findNext', () => show(cur + 1), 'ib');
  const into = h('input', { type: 'text', spellcheck: 'false', 'data-i18n-placeholder': 'preview.replaceWith', 'data-i18n-aria': 'preview.replaceWith' });
  const swap = h('div', { class: 'preview-replace' }, into,
    iconBtn('replace', 'preview.replace', () => replaceOne(), 'ib'),
    iconBtn('replaceAll', 'preview.replaceAll', () => replaceAll(), 'ib'));
  const toggle = h('button', { type: 'button', class: 'ib', 'aria-pressed': 'false', 'data-i18n-title': 'files.regex', 'data-i18n-aria': 'files.regex', onclick: () => toggleRegex() }, '.*');
  const bar = h('div', { class: 'preview-find', role: 'search', hidden: true }, input, toggle, count, prev, next, iconBtn('close', 'preview.findClose', () => close(), 'ib'), swap);
  const button = iconBtn('search', 'preview.search', () => open(), 'ib');

  const view = () => body.querySelector('.markdown');
  const supported = () => area.isConnected || view() !== null;
  // Bei einem ungültigen Ausdruck kommt null zurück. Mit 'm' gelten ^ und $ je Zeile.
  function pattern() {
    if (!regex) return new RegExp(input.value.replace(/[.*+?^${}()|[\]\\]/g, '\\$&'), 'giu');
    try { return new RegExp(input.value, 'gimu'); } catch { return null; }
  }
  // Leere Treffer (etwa von a* oder ^) lassen sich weder markieren noch ersetzen.
  function matches(text) {
    const re = pattern();
    return re ? [...text.matchAll(re)].filter((m) => m[0]) : [];
  }

  // Im Regex-Modus stehen $1, $<name>, $& und $$ für Gruppe, ganzen Treffer und Dollarzeichen; was auf keine Gruppe passt, bleibt stehen.
  // \n, \t und \\ stehen für Zeilenumbruch, Tab und Backslash. Alles in einem Durchgang, damit Text aus Gruppen unverändert bleibt.
  function replacement(m) {
    if (!regex) return into.value;
    return into.value.replace(/\\([nt\\])|\$(\$|&|\d{1,2}|<([^>]*)>)/g, (all, esc, key, name) => {
      if (esc) return { n: '\n', t: '\t', '\\': '\\' }[esc];
      if (key === '$') return '$';
      if (key === '&') return m[0];
      if (name !== undefined) return m.groups && Object.hasOwn(m.groups, name) ? m.groups[name] ?? '' : all;
      // Bei zwei Ziffern ohne passende Gruppe gilt nur die erste: $10 ist dann $1 und eine 0.
      const len = [key.length, 1].find((n) => +key.slice(0, n) >= 1 && +key.slice(0, n) < m.length);
      return len ? (m[+key.slice(0, len)] ?? '') + key.slice(len) : all;
    });
  }

  function clear() {
    if (box?.classList.contains('find-mirror')) box.remove();
    else if (box) { box.querySelectorAll('mark.find-hit').forEach((m) => m.replaceWith(m.textContent)); box.normalize(); }
    box = null; hits = []; cur = -1;
  }

  // Treffer, die über mehrere Textknoten reichen (etwa halb fett), werden nicht gefunden.
  function markAll(root) {
    const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
    const nodes = [];
    while (walker.nextNode()) nodes.push(walker.currentNode);
    const found = [];
    for (const node of nodes) {
      const text = node.data;
      const parts = [];
      let end = 0;
      for (const m of matches(text)) {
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
    clearTimeout(pending);
    clear();
    count.textContent = '';
    swap.hidden = !area.isConnected; // Die Markdown-Ansicht ist nur zum Lesen.
    if (bar.hidden || !input.value) return;
    if (area.isConnected) {
      box = h('div', { class: 'find-mirror', 'aria-hidden': 'true' }, area.value);
      body.prepend(box);
    } else box = view();
    hits = markAll(box);
    // Der Zusatz kommt erst nach dem Markieren, damit etwa \s+ ihn nicht trifft.
    if (area.isConnected) { box.append('\n\u200b'); fit(); }
    if (hits.length) show(Math.min(Math.max(at, 0), hits.length - 1), scroll); else count.textContent = pattern() ? '0/0' : tr('err.regex');
  }

  function toggleRegex() {
    regex = !regex;
    toggle.setAttribute('aria-pressed', String(regex));
    run(0); input.focus();
  }

  // Über execCommand bleibt die Änderung mit Rückgängig (Strg/Cmd+Z im Textfeld) umkehrbar.
  // Große Änderungen gehen direkt ins Textfeld; dann kommt false zurück.
  function insert(start, end, text) {
    const back = document.activeElement;
    const undoable = Math.max(end - start, text.length) <= MAX_UNDOABLE;
    area.focus();
    area.setSelectionRange(start, end);
    if (!undoable || !document.execCommand(text ? 'insertText' : 'delete', false, text)) {
      area.setRangeText(text, start, end, 'end');
      area.dispatchEvent(new Event('input'));
    }
    back?.focus();
    return undoable;
  }

  // Ersetzt den markierten Treffer und springt zum nächsten dahinter.
  function replaceOne() {
    if (!area.isConnected || !hits.length) return;
    const m = matches(area.value)[cur];
    if (!m) return;
    const text = replacement(m);
    const end = m.index + text.length;
    insert(m.index, m.index + m[0].length, text);
    run(cur, false); // bei großen Dateien nicht auf die Pause warten
    const next = matches(area.value).findIndex((x) => x.index >= end);
    show(Math.max(next, 0));
  }

  // Ersetzt alle Treffer, auch die über der Markierungsgrenze, in einem Schritt.
  function replaceAll() {
    if (!area.isConnected || !input.value) return;
    const text = area.value;
    const all = matches(text);
    if (!all.length) return;
    const start = all[0].index;
    const last = all[all.length - 1];
    const end = last.index + last[0].length;
    const scroll = area.scrollTop;
    // Aus den Treffern im ganzen Text zusammengesetzt, damit ^, $ und Lookarounds denselben Zusammenhang sehen.
    const replaced = all.map((m, i) => (i ? text.slice(all[i - 1].index + all[i - 1][0].length, m.index) : '') + replacement(m)).join('');
    const undoable = insert(start, end, replaced);
    run(cur, false);
    area.scrollTop = scroll;
    fit();
    toast(tr(undoable ? 'preview.replaced' : 'preview.replacedNoUndo', all.length));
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
  area.addEventListener('input', () => { // Beim Tippen nicht wegspringen.
    if (area.value.length <= BIG || bar.hidden) return run(cur, false);
    clear(); // Die alte Kopie passt nicht mehr zum Text.
    clearTimeout(pending);
    pending = setTimeout(run, 400, cur, false);
  });
  area.addEventListener('scroll', fit);
  new ResizeObserver(fit).observe(area);

  return { bar, button, open, close, refresh, isOpen: () => !bar.hidden };
};
