'use strict';
// Editor für Word-Dateien: jeder Absatz ist ein eigenes Eingabefeld, gesperrte bleiben stehen.
// Änderungen an Formatierung und Absätzen bauen die Absätze aus Textstücken { text, r, f, cls } neu auf.
window.createDocxEditor = (html, changed) => {
  const KINDS = ['p', 'h1', 'h2', 'h3', 'ul', 'ol'];
  const FORMATS = { b: 'B, STRONG', i: 'I, EM', u: 'U' };
  const EDITABLE = '.docx-p:not(.locked)';

  const page = h('div', { class: 'docx-page', tabindex: '-1' });
  page.innerHTML = html; // Kommt aus dem Backend, das allen Text der Datei maskiert.
  // Jeder Schritt ist eine Kopie des Dokuments; bei langen Dokumenten werden es deshalb weniger.
  const maxUndo = Math.max(10, Math.min(100, Math.floor(500_000 / $$('.docx-p', page).length)));
  let current = null; // zuletzt benutzter Absatz
  let undo = [];
  let redo = [];
  let typing = '';

  const paragraphs = () => $$(EDITABLE, page);
  const isEditable = (node) => Boolean(node?.matches(EDITABLE));
  const textOf = (parts) => parts.map((x) => x.text).join('');

  // Format des ersten Textstücks, für den Fall, dass im Absatz keines mehr übrig ist.
  const base = (p) => ({ r: p.dataset.r ?? null, f: p.dataset.f ?? '', cls: p.dataset.cls ?? '' });

  function pieces(p) {
    const walker = document.createTreeWalker(p, NodeFilter.SHOW_TEXT);
    const out = [];
    while (walker.nextNode()) {
      const node = walker.currentNode;
      const span = node.parentElement.closest('span[data-f]');
      const like = span ? { r: span.dataset.r ?? null, f: span.dataset.f, cls: span.className } : out.at(-1) ?? base(p);
      // Der Webview setzt beim Tippen manchmal eigene Elemente wie <b>.
      const f = Object.keys(FORMATS).filter((key) => like.f.includes(key) || p.contains(node.parentElement.closest(FORMATS[key]))).join('');
      if (node.data) out.push({ text: node.data, r: like.r, f, cls: like.cls });
    }
    return out;
  }

  function fill(p, parts) {
    const merged = parts.filter((x) => x.text).reduce((all, x) => {
      const last = all.at(-1);
      return last && last.r === x.r && last.f === x.f && last.cls === x.cls ? [...all.slice(0, -1), { ...last, text: last.text + x.text }] : [...all, x];
    }, []);
    p.replaceChildren(...merged.map((x) => h('span', { 'data-r': x.r, 'data-f': x.f, class: x.cls }, x.text)));
    const [first] = merged;
    if (first) {
      if (first.r === null) delete p.dataset.r; else p.dataset.r = first.r;
      p.dataset.f = first.f; p.dataset.cls = first.cls;
    }
    const text = textOf(merged);
    // Ohne Platzhalter hätte eine leere letzte Zeile keine Höhe.
    if (!text || text.endsWith('\n')) p.append(h('br'));
  }

  // Teilt die Textstücke an einer Zeichenposition.
  function cut(parts, at) {
    const before = []; const after = [];
    let pos = 0;
    for (const x of parts) {
      const split = Math.min(Math.max(at - pos, 0), x.text.length);
      if (split > 0) before.push({ ...x, text: x.text.slice(0, split) });
      if (split < x.text.length) after.push({ ...x, text: x.text.slice(split) });
      pos += x.text.length;
    }
    return [before, after];
  }

  // Markierung als Zeichenpositionen im Absatz.
  function selection() {
    const sel = getSelection();
    if (!sel.rangeCount) return null;
    const range = sel.getRangeAt(0);
    const node = range.startContainer;
    const p = (node.nodeType === Node.ELEMENT_NODE ? node : node.parentElement)?.closest(EDITABLE);
    if (!p || !page.contains(p) || !p.contains(range.endContainer)) return null;
    const offset = (container, at) => { const r = document.createRange(); r.selectNodeContents(p); r.setEnd(container, at); return r.toString().length; };
    return { p, start: offset(range.startContainer, range.startOffset), end: offset(range.endContainer, range.endOffset), range };
  }

  function point(p, at) {
    const walker = document.createTreeWalker(p, NodeFilter.SHOW_TEXT);
    let left = at;
    let last = null;
    while (walker.nextNode()) {
      last = walker.currentNode;
      if (left <= last.length) return [last, left];
      left -= last.length;
    }
    return last ? [last, last.length] : [p, 0];
  }

  function select(p, start, end = start) {
    p.focus();
    getSelection().setBaseAndExtent(...point(p, start), ...point(p, end));
    current = p;
    sync();
  }

  // ---------- Rückgängig ----------
  function snapshot() {
    const s = selection();
    const p = s?.p ?? current;
    // Kopierte Knoten teilen sich die Bilddaten; HTML-Text würde sie je Schritt vervielfachen.
    return { nodes: [...page.childNodes].map((n) => n.cloneNode(true)), index: paragraphs().indexOf(p), at: s?.start ?? 0 };
  }
  function remember() {
    undo = [...undo.slice(1 - maxUndo), snapshot()];
    redo = []; typing = '';
  }
  function restore(from, to) {
    if (!from.length) return;
    to.push(snapshot());
    const state = from.pop();
    page.replaceChildren(...state.nodes);
    typing = ''; current = null;
    const p = paragraphs()[state.index];
    if (p) select(p, state.at);
    else page.focus({ preventScroll: true }); // Sonst erreicht das nächste Strg+Z den Editor nicht.
    changed();
  }

  // ---------- Absätze ----------
  function newParagraph(source, kind) {
    return h('div', { class: 'docx-p', contenteditable: 'true', 'data-from': source.dataset.id ?? source.dataset.from, 'data-kind': kind, 'data-level': source.dataset.level, 'data-r': source.dataset.r, 'data-f': source.dataset.f, 'data-cls': source.dataset.cls });
  }

  // Ersetzt die Markierung durch eine Absatzgrenze und liefert den neuen Absatz.
  function split(p, start, end) {
    const parts = pieces(p);
    const [before] = cut(parts, start);
    const [, after] = cut(parts, end);
    const kind = p.dataset.kind;
    const next = newParagraph(p, kind.startsWith('h') && !after.length ? 'p' : kind);
    fill(p, before); fill(next, after);
    p.after(next);
    return next;
  }

  function enter(s) {
    remember();
    // Ein leerer Listenpunkt beendet die Liste.
    if (['ul', 'ol'].includes(s.p.dataset.kind) && !textOf(pieces(s.p))) { s.p.dataset.kind = 'p'; select(s.p, 0); }
    else select(split(s.p, s.start, s.end), 0);
    changed();
  }

  // Text mit Formatierung an der Stelle davor einsetzen.
  function insert(s, text) {
    const parts = pieces(s.p);
    const [before] = cut(parts, s.start);
    const [, after] = cut(parts, s.end);
    const like = before.at(-1) ?? after[0] ?? base(s.p);
    fill(s.p, [...before, { ...like, text }, ...after]);
    select(s.p, s.start + text.length);
  }

  // Hängt `p` an den Absatz davor. Nicht jeder Absatz der Datei lässt sich entfernen.
  function join(p) {
    const prev = p?.previousElementSibling;
    if (!isEditable(p) || !isEditable(prev)) return;
    const dropPrev = prev.dataset.id === undefined && !textOf(pieces(prev));
    if (!dropPrev && p.dataset.id !== undefined && !('join' in p.dataset)) return;
    remember();
    if (dropPrev) { prev.remove(); select(p, 0); }
    else {
      const head = pieces(prev);
      fill(prev, [...head, ...pieces(p)]);
      p.remove();
      select(prev, textOf(head).length);
    }
    changed();
  }

  // ---------- Formatierung ----------
  function format(key) {
    const s = selection();
    if (!s || s.start === s.end) { toast(tr('preview.selectFirst')); return; }
    remember();
    const [before, rest] = cut(pieces(s.p), s.start);
    const [middle, after] = cut(rest, s.end - s.start);
    const on = middle.every((x) => x.f.includes(key));
    const next = middle.map((x) => ({ ...x, f: Object.keys(FORMATS).filter((k) => (k === key ? !on : x.f.includes(k))).join('') }));
    fill(s.p, [...before, ...next, ...after]);
    select(s.p, s.start, s.end);
    changed();
  }

  function setKind(kind) {
    const p = current;
    if (!p?.isConnected || p.dataset.kind === kind) return;
    remember();
    p.dataset.kind = kind;
    select(p, 0);
    changed();
  }

  // ---------- Werkzeugleiste ----------
  const styleSelect = h('select', { 'data-i18n-aria': 'preview.style', 'data-i18n-title': 'preview.style', onchange: () => setKind(styleSelect.value) },
    KINDS.map((k) => h('option', { value: k, 'data-i18n': `preview.kind.${k}` })));
  const formatButton = (key, label, name) => h('button', {
    type: 'button', class: `ib fmt-${key}`, 'data-i18n-title': name, 'data-i18n-aria': name,
    onmousedown: (e) => e.preventDefault(), // Die Markierung bleibt stehen.
    onclick: () => format(key),
  }, label);
  const bar = h('div', { class: 'docx-bar' }, styleSelect,
    formatButton('b', 'B', 'preview.bold'), formatButton('i', 'I', 'preview.italic'), formatButton('u', 'U', 'preview.underline'));
  const el = h('div', { class: 'docx-edit' }, bar, page);
  translate(el);

  function sync() {
    if (current) styleSelect.value = current.dataset.kind;
  }

  // ---------- Tasten und Eingaben ----------
  function neighbour(p, step) {
    const all = paragraphs();
    return all[all.indexOf(p) + step];
  }

  // Jeder Absatz ist ein eigenes Feld; die Pfeiltasten wechseln an den Rändern selbst.
  function move(e, s) {
    const line = s.range.getClientRects()[0];
    const box = s.p.getBoundingClientRect();
    const length = textOf(pieces(s.p)).length;
    const step = (e.key === 'ArrowUp' && (!line || line.top - box.top < line.height)) || (e.key === 'ArrowLeft' && s.start === 0) ? -1
      : (e.key === 'ArrowDown' && (!line || box.bottom - line.bottom < line.height)) || (e.key === 'ArrowRight' && s.start === length) ? 1 : 0;
    const next = step && neighbour(s.p, step);
    if (!next) return;
    e.preventDefault();
    select(next, step < 0 ? textOf(pieces(next)).length : 0);
  }

  page.addEventListener('keydown', (e) => {
    if (e.isComposing) return;
    const mod = window.api.platform === 'darwin' ? e.metaKey : e.ctrlKey;
    const key = e.key.toLowerCase();
    if (/^(Arrow|Home|End|Page)/.test(e.key)) typing = '';
    if (mod && ['b', 'i', 'u'].includes(key)) { e.preventDefault(); format(key); return; }
    if (mod && (key === 'z' || key === 'y')) {
      e.preventDefault();
      if (key === 'y' || e.shiftKey) restore(redo, undo); else restore(undo, redo);
      return;
    }
    const s = selection();
    if (!s || mod || e.altKey) return;
    const collapsed = s.start === s.end;
    if (e.key === 'Enter') {
      e.preventDefault();
      if (e.shiftKey) { remember(); insert(s, '\n'); changed(); } else enter(s);
    } else if (e.key === 'Tab' && !e.shiftKey) {
      e.preventDefault(); remember(); insert(s, '\t'); changed();
    } else if (e.key === 'Backspace' && collapsed && s.start === 0) {
      e.preventDefault();
      if (['ul', 'ol'].includes(s.p.dataset.kind)) setKind('p'); else join(s.p);
    } else if (e.key === 'Delete' && collapsed && s.start === textOf(pieces(s.p)).length) {
      e.preventDefault(); join(s.p.nextElementSibling);
    } else if (e.key.startsWith('Arrow') && !e.shiftKey && collapsed) move(e, s);
  });

  page.addEventListener('beforeinput', (e) => {
    const type = e.inputType;
    const s = selection();
    if (type === 'historyUndo') { e.preventDefault(); restore(undo, redo); return; }
    if (type === 'historyRedo') { e.preventDefault(); restore(redo, undo); return; }
    // Eigene Absätze und Formatierungen des Webviews würden beim Speichern verloren gehen.
    if (type === 'insertParagraph' || type === 'insertLineBreak') {
      e.preventDefault();
      if (s && type === 'insertParagraph') enter(s); else if (s) { remember(); insert(s, '\n'); changed(); }
      return;
    }
    if (type.startsWith('format') || type === 'insertFromDrop' || type === 'deleteByDrag' || type === 'insertFromPaste') { e.preventDefault(); return; }
    // Fortlaufendes Tippen ist ein einziger Schritt für Rückgängig.
    const step = `${type}:${paragraphs().indexOf(s?.p)}`;
    if (step !== typing) { remember(); typing = step; }
  });

  // Eingefügt wird nur reiner Text; jede Zeile wird ein Absatz.
  page.addEventListener('paste', (e) => {
    e.preventDefault();
    const s = selection();
    const text = e.clipboardData.getData('text/plain').replace(/\r\n?/g, '\n');
    if (!s || !text) return;
    remember();
    const [first, ...lines] = text.split('\n');
    insert(s, first);
    for (const line of lines) {
      const at = selection();
      const next = split(at.p, at.start, at.end);
      select(next, 0);
      if (line) insert(selection(), line);
    }
    changed();
  });

  page.addEventListener('input', () => changed());
  page.addEventListener('mousedown', () => { typing = ''; });
  page.addEventListener('dragstart', (e) => e.preventDefault());
  page.addEventListener('focusin', (e) => { current = e.target.closest(EDITABLE); sync(); });

  // ---------- Suche (ui/find.js) ----------
  // Text eines Absatzes, auch über Formatgrenzen hinweg, mit den Knoten zu den Zeichenpositionen.
  function content(p) {
    const walker = document.createTreeWalker(p, NodeFilter.SHOW_TEXT | NodeFilter.SHOW_ELEMENT);
    const nodes = [];
    let text = '';
    while (walker.nextNode()) {
      const node = walker.currentNode;
      if (node.nodeType === Node.TEXT_NODE) { nodes.push({ node, at: text.length }); text += node.data; }
      // Ein <br> am Ende ist nur der Platzhalter für die leere letzte Zeile.
      else if (node.nodeName === 'BR' && node !== p.lastChild) text += '\n';
    }
    return { text, nodes };
  }

  // Treffer in allen Absätzen, auch den gesperrten; `matches(text, limit)` kommt aus ui/find.js.
  function search(matches, limit) {
    const hits = [];
    for (const p of $$('.docx-p', page)) {
      for (const m of matches(content(p).text, limit - hits.length)) hits.push({ p, from: m.index, to: m.index + m[0].length });
      if (hits.length >= limit) break;
    }
    return hits;
  }

  // Anfang und Ende eines Treffers als Knoten und Zeichenposition.
  function bounds({ p, from, to }, nodes) {
    const first = nodes.findLast((x) => x.at <= from);
    const last = nodes.findLast((x) => x.at < to);
    // Treffer nur aus Zeilenumbrüchen: den ganzen Absatz nehmen.
    if (!first || !last) return { startContainer: p, startOffset: 0, endContainer: p, endOffset: p.childNodes.length };
    return {
      startContainer: first.node, startOffset: Math.min(from - first.at, first.node.length),
      endContainer: last.node, endOffset: Math.min(to - last.at, last.node.length),
    };
  }

  // Markiert ohne Eingriff ins Dokument, damit Speichern und Rückgängig unberührt bleiben.
  function mark(hits, cur) {
    if (!window.Highlight) return; // ältere Webviews: nur das Hinrollen
    CSS.highlights.delete('find-hit');
    CSS.highlights.delete('find-current');
    if (!hits.length) return;
    const nodes = new Map();
    const ranges = hits.map((hit) => {
      if (!nodes.has(hit.p)) nodes.set(hit.p, content(hit.p).nodes);
      // Keine Range: Die würde jeder Änderung folgen; bei vielen Treffern dauert Ersetzen dann Sekunden.
      return new StaticRange(bounds(hit, nodes.get(hit.p)));
    });
    CSS.highlights.set('find-hit', new Highlight(...ranges));
    if (ranges[cur]) {
      const highlight = new Highlight(ranges[cur]);
      highlight.priority = 1;
      CSS.highlights.set('find-current', highlight);
    }
  }

  function reveal(hit) {
    if (!hit.p.isConnected) return; // Rückgängig hat die Absätze ersetzt; die neue Suche folgt gleich.
    const b = bounds(hit, content(hit.p).nodes);
    const range = document.createRange();
    range.setStart(b.startContainer, b.startOffset);
    range.setEnd(b.endContainer, b.endOffset);
    const at = range.getBoundingClientRect();
    const view = page.getBoundingClientRect();
    if (at.top < view.top || at.bottom > view.bottom) page.scrollTop += at.top - view.top - page.clientHeight / 3;
  }
  // Ersetzt den Treffer `only` oder ohne ihn alle Treffer, als ein Schritt für Rückgängig. Gesperrte Absätze bleiben.
  // Der neue Text bekommt das Format, mit dem der Treffer beginnt.
  function replace(matches, textFor, only) {
    const targets = only ? [only.p].filter((p) => p.isConnected && isEditable(p)) : paragraphs();
    const changes = targets.map((p) => {
      const parts = pieces(p);
      const found = matches(textOf(parts));
      return { p, parts, found: only ? found.filter((m) => m.index === only.from) : found };
    }).filter((x) => x.found.length);
    const locked = only ? 0 : $$('.docx-p.locked', page).reduce((n, p) => n + matches(content(p).text).length, 0);
    const done = { count: 0, locked, p: null, end: 0 };
    if (!changes.length) return done;
    remember();
    for (const { p, parts, found } of changes) {
      const out = [];
      let rest = parts;
      let pos = 0; // Stelle im alten Text, an der `rest` beginnt
      for (const m of found) {
        const [keep, tail] = cut(rest, m.index - pos);
        const [old, after] = cut(tail, m[0].length);
        const text = textFor(m);
        for (const x of keep) out.push(x);
        out.push({ ...old[0], text });
        rest = after; pos = m.index + m[0].length;
        done.count += 1; done.p = p; done.end = m.index + text.length;
      }
      fill(p, [...out, ...rest]);
    }
    changed();
    return done;
  }

  // Nach dem Schließen der Suche steht der Cursor beim Treffer, sonst könnte man weit weg davon weiterschreiben.
  function resume(hit) {
    if (isEditable(hit?.p) && hit.p.isConnected) select(hit.p, hit.from);
    else page.focus({ preventScroll: true });
  }
  el.finder = { search, mark, reveal, resume, replace };

  // Form, die docx_edit::Block erwartet.
  const blocks = () => paragraphs().map((p) => ({
    id: p.dataset.id === undefined ? null : Number(p.dataset.id),
    from: p.dataset.from === undefined ? null : Number(p.dataset.from),
    kind: p.dataset.kind,
    runs: pieces(p).map((x) => ({ r: x.r === null ? null : Number(x.r), text: x.text, b: x.f.includes('b'), i: x.f.includes('i'), u: x.f.includes('u') })),
  }));

  paragraphs().forEach((p) => fill(p, pieces(p)));
  $$('.locked', page).forEach((p) => { p.title = tr('preview.locked'); });
  const initial = JSON.stringify(blocks());

  return { el, blocks, dirty: () => JSON.stringify(blocks()) !== initial };
};
