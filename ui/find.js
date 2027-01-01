'use strict';
// Suche (und Ersetzen im Text- und Word-Editor) in der Vorschau: markiert Treffer in der Markdown-Ansicht, im Editor (ui/editor.js)
// in der Excel-Tabelle (ui/xlsxedit.js)
// im Word-Editor (ui/docxedit.js) oder in den PowerPoint-Folien (ui/pptxview.js).
window.createFind = (body, editor) => {
  const MAX_HITS = 2000; // Mehr Markierungen würden die Oberfläche ausbremsen.
  const BIG = 1 << 20; // Ab dieser Länge wird beim Tippen erst nach einer Pause neu gesucht.
  let pending = 0;
  let wanted = false; // Leiste vom Benutzer geöffnet
  let hits = [];
  let cur = -1;
  let box = null;     // Markdown-Ansicht mit den Markierungen; sonst null
  let own = null;     // Excel-Tabelle oder Word-Editor mit den Markierungen; sonst null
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
  const editing = () => editor.el.isConnected;
  const finder = () => body.querySelector('.xlsx, .docx-edit, .pptx')?.finder;
  const supported = () => editing() || view() !== null || Boolean(finder());
  // Bei einem ungültigen Ausdruck kommt null zurück. Mit 'm' gelten ^ und $ je Zeile.
  function pattern() {
    if (!regex) return new RegExp(input.value.replace(/[.*+?^${}()|[\]\\]/g, '\\$&'), 'giu');
    try { return new RegExp(input.value, 'gimu'); } catch { return null; }
  }
  // Leere Treffer (etwa von a* oder ^) lassen sich weder markieren noch ersetzen.
  function matches(text, limit = Infinity, re = pattern()) {
    const found = [];
    for (const m of re ? text.matchAll(re) : []) {
      if (m[0] && found.push(m) >= limit) break;
    }
    return found;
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
    if (box) { box.querySelectorAll('mark.find-hit').forEach((m) => m.replaceWith(m.textContent)); box.normalize(); }
    else if (own) own.mark([], -1);
    else if (hits.length) editor.mark([], -1);
    box = null; own = null; hits = []; cur = -1;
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

  function show(i, scroll = true) {
    if (!hits.length) return;
    const previous = hits[cur];
    cur = (i + hits.length) % hits.length;
    if (box) {
      previous?.classList.remove('current');
      hits[cur].classList.add('current');
      if (scroll) hits[cur].scrollIntoView({ block: 'nearest' });
    } else if (own) {
      own.mark(hits, cur);
      if (scroll) own.reveal(hits[cur]);
    } else {
      editor.mark(hits, cur);
      if (scroll) editor.reveal(hits[cur].from);
    }
    count.textContent = `${cur + 1}/${hits.length}${hits.length >= MAX_HITS ? '+' : ''}`;
  }

  // Sucht neu und springt zum Treffer mit der Nummer `at`.
  function run(at, scroll = true) {
    clearTimeout(pending);
    clear();
    count.textContent = '';
    swap.hidden = !editing() && !finder()?.replace; // Ersetzen gibt es im Text- und im Word-Editor.
    if (bar.hidden || !input.value) return;
    if (editing()) hits = matches(editor.value, MAX_HITS).map((m) => ({ from: m.index, to: m.index + m[0].length }));
    else if (finder()) {
      own = finder();
      const re = pattern(); // einmal für alle Zellen bzw. Absätze
      hits = re ? own.search((text, limit) => matches(text, limit, re), MAX_HITS) : [];
    } else { box = view(); hits = markAll(box); }
    if (hits.length) show(Math.min(Math.max(at, 0), hits.length - 1), scroll); else count.textContent = pattern() ? '0/0' : tr('err.regex');
  }

  function toggleRegex() {
    regex = !regex;
    toggle.setAttribute('aria-pressed', String(regex));
    run(0); input.focus();
  }

  // Ersetzt den markierten Treffer und springt zum nächsten dahinter.
  function replaceOne() {
    if (!editing()) return replaceInWord();
    if (!hits.length) return;
    const m = matches(editor.value, cur + 1)[cur];
    if (!m) return;
    const text = replacement(m);
    const end = m.index + text.length;
    editor.replace({ from: m.index, to: m.index + m[0].length, insert: text });
    run(cur, false); // bei großen Dateien nicht auf die Pause warten
    show(Math.max(hits.findIndex((x) => x.from >= end), 0));
  }

  // Ersetzt alle Treffer, auch die über der Markierungsgrenze, in einem Schritt.
  function replaceAll() {
    if (!input.value) return;
    if (!editing()) return replaceAllInWord();
    const all = matches(editor.value);
    if (!all.length) return;
    // Jeder Treffer einzeln: So bleiben Ansicht und Cursor stehen.
    editor.replace(all.map((m) => ({ from: m.index, to: m.index + m[0].length, insert: replacement(m) })));
    run(cur, false);
    toast(tr('preview.replaced', all.length));
  }

  function replaceInWord() {
    if (!finder()?.replace) return;
    run(cur, false); // Die Treffer könnten noch vom Stand vor der letzten Eingabe sein.
    if (!hits.length) return;
    const re = pattern();
    const done = own.replace((text) => matches(text, Infinity, re), replacement, hits[cur]);
    if (!done.count) { toast(tr('preview.locked')); show(cur + 1); return; }
    run(cur, false);
    // Weiter beim ersten Treffer hinter dem eingesetzten Text.
    show(Math.max(hits.findIndex((x) => (x.p === done.p ? x.from >= done.end : done.p.compareDocumentPosition(x.p) & Node.DOCUMENT_POSITION_FOLLOWING)), 0));
  }

  function replaceAllInWord() {
    const word = finder();
    const re = pattern();
    if (!word?.replace || !re) return;
    const done = word.replace((text) => matches(text, Infinity, re), replacement);
    if (!done.count && !done.locked) return;
    run(cur, false);
    toast(done.locked ? tr('preview.replacedLocked', done.count, done.locked) : tr('preview.replaced', done.count));
  }

  // Nach jedem Wechsel des Inhalts aufrufen.
  function refresh() {
    button.hidden = !supported();
    bar.hidden = !wanted || !supported();
    run(cur, !finder()); // Nach dem Speichern bleibt die Stelle in Tabelle und Word-Editor stehen.
  }

  // Nach Änderungen an Tabellenzellen oder im Word-Editor: Treffer neu bestimmen, ohne wegzuspringen.
  // Erst nach einer Pause: Bei großen Dateien würde eine Suche je Tastendruck das Tippen bremsen.
  const update = () => {
    if (bar.hidden) return;
    clearTimeout(pending);
    pending = setTimeout(run, 300, cur, false);
  };

  function open() {
    if (!supported()) return;
    wanted = true; bar.hidden = false;
    run(cur);
    input.focus(); input.select();
  }

  function close() {
    const at = own, hit = hits[cur];
    wanted = false; bar.hidden = true; clear();
    if (at?.resume) at.resume(hit); // Word-Editor
    else body.querySelector('.cm-content, .markdown, .xlsx-grid, .pptx')?.focus();
  }

  input.addEventListener('keydown', (e) => {
    if (e.key !== 'Enter' || e.isComposing) return;
    e.preventDefault(); show(cur + (e.shiftKey ? -1 : 1));
  });
  into.addEventListener('keydown', (e) => {
    if (e.key !== 'Enter' || e.isComposing) return;
    e.preventDefault(); replaceOne();
  });
  editor.onChange(() => { // Beim Tippen nicht wegspringen.
    if (editor.length <= BIG || bar.hidden) return run(cur, false);
    clear(); // Die alten Treffer passen nicht mehr zum Text.
    clearTimeout(pending);
    pending = setTimeout(run, 400, cur, false);
  });

  return { bar, button, open, close, refresh, update, isOpen: () => !bar.hidden };
};
