'use strict';
// Folienansicht für PowerPoint-Dateien: je Folie Texte, Tabellen und Bilder untereinander, ohne das Folienlayout.
// Beim Bearbeiten ist jeder Absatz ein Eingabefeld.
// Folien in der Form von pptx::Shape; `changes()` liefert die Form von pptx::Change.
window.createPptxView = (slides, { editing, changed = () => {} }) => {
  const edits = new Map(); // "Folie,Absatz" → { slide, id, text }

  // Ein <br> am Ende ist nur der Platzhalter für die leere letzte Zeile.
  function content(p) {
    const walker = document.createTreeWalker(p, NodeFilter.SHOW_TEXT | NodeFilter.SHOW_ELEMENT);
    const nodes = [];
    let text = '';
    while (walker.nextNode()) {
      const node = walker.currentNode;
      if (node.nodeType === Node.TEXT_NODE) { nodes.push({ node, at: text.length }); text += node.data; }
      else if (node.nodeName === 'BR' && node !== p.lastChild) text += '\n';
    }
    return { text, nodes };
  }

  // Ersetzt die Markierung durch reinen Text; der Webview würde eigene Elemente einsetzen.
  function insert(p, text) {
    const selection = getSelection();
    if (!selection.rangeCount) return;
    const range = selection.getRangeAt(0);
    if (!p.contains(range.startContainer) || !p.contains(range.endContainer)) return;
    const node = document.createTextNode(text);
    range.deleteContents();
    range.insertNode(node);
    selection.collapse(node, node.length);
    if (content(p).text.endsWith('\n') && p.lastChild?.nodeName !== 'BR') p.append(h('br'));
    p.dispatchEvent(new Event('input'));
  }

  function paragraph(slide, para) {
    const p = h('div', { class: `pptx-p${para.locked && editing ? ' locked' : ''}`, 'data-level': para.level }, para.text);
    if (!para.text || para.text.endsWith('\n')) p.append(h('br'));
    if (!editing) return p;
    if (para.locked) { p.title = tr('preview.locked'); return p; }
    p.setAttribute('contenteditable', 'plaintext-only');
    p.addEventListener('input', () => {
      const key = `${slide},${para.id}`;
      const { text } = content(p);
      if (text === para.text) edits.delete(key); else edits.set(key, { slide, id: para.id, text });
      p.classList.toggle('edited', edits.has(key));
      changed();
    });
    p.addEventListener('keydown', (e) => {
      if (e.key !== 'Enter' || e.isComposing) return;
      e.preventDefault(); insert(p, '\n');
    });
    p.addEventListener('paste', (e) => {
      e.preventDefault(); insert(p, e.clipboardData.getData('text/plain').replace(/\r\n?/g, '\n'));
    });
    p.addEventListener('drop', (e) => e.preventDefault());
    return p;
  }

  function shape(slide, item) {
    if (item.kind === 'image') return h('img', { src: item.src, alt: '' });
    const paragraphs = (list) => list.map((para) => paragraph(slide, para));
    if (item.kind === 'text') return h('div', { class: item.title ? 'pptx-title' : 'pptx-text' }, paragraphs(item.paras));
    return h('table', {}, h('tbody', {}, item.rows.map((row) => h('tr', {},
      row.map((cell) => h('td', { colspan: cell.cols, rowspan: cell.rows }, paragraphs(cell.paras)))))));
  }

  const el = h('div', { class: 'pptx', tabindex: '0' }, slides.map((shapes, i) => h('section', {},
    h('h4', {}, tr('pptx.slide', i + 1)),
    h('div', { class: 'pptx-slide' }, shapes.map((item) => shape(i, item))))));

  // ---------- Suche (ui/find.js) ----------
  function search(matches, limit) {
    const hits = [];
    for (const p of $$('.pptx-p', el)) {
      for (const m of matches(content(p).text, limit - hits.length)) hits.push({ p, from: m.index, to: m.index + m[0].length });
      if (hits.length >= limit) break;
    }
    return hits;
  }

  function bounds({ p, from, to }) {
    const { nodes } = content(p);
    const first = nodes.findLast((x) => x.at <= from);
    const last = nodes.findLast((x) => x.at < to);
    const range = document.createRange();
    if (!first || !last) range.selectNodeContents(p);
    else {
      range.setStart(first.node, Math.min(from - first.at, first.node.length));
      range.setEnd(last.node, Math.min(to - last.at, last.node.length));
    }
    return range;
  }

  function mark(hits, cur) {
    if (!window.Highlight) return; // ältere Webviews: nur das Hinrollen
    CSS.highlights.delete('find-hit');
    CSS.highlights.delete('find-current');
    if (!hits.length) return;
    const ranges = hits.map((hit) => new StaticRange(bounds(hit)));
    CSS.highlights.set('find-hit', new Highlight(...ranges));
    if (ranges[cur]) {
      const highlight = new Highlight(ranges[cur]);
      highlight.priority = 1;
      CSS.highlights.set('find-current', highlight);
    }
  }

  const reveal = (hit) => hit.p.scrollIntoView({ block: 'nearest' });
  el.finder = { search, mark, reveal };

  return { el, changes: () => [...edits.values()], dirty: () => edits.size > 0 };
};
