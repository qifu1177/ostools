'use strict';
// Folienansicht für PowerPoint-Dateien: jede Folie maßstäblich, mit Formen an ihrer Position, Farben und Textformaten.
// Beim Bearbeiten ist jeder Absatz der Folie ein Eingabefeld; Inhalte aus Layout und Master bleiben fest.
// Daten in der Form von pptx::Opened; `changes()` liefert die Form von pptx::Change.
window.createPptxView = ({ width, height, slides, images }, { editing, changed = () => {} }) => {
  const edits = new Map(); // "Folie,Absatz" → { slide, id, text }
  // Alle Längen beziehen sich auf die Folienbreite, so skaliert die Folie mit dem Fenster.
  const u = (emu) => `${(emu / width) * 100}cqw`;
  const pt = (points) => u(points * 12700);
  const picture = (index) => (index == null ? '' : `url("${images[index]}")`);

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

  const fontStyle = (font) => ({
    fontSize: font.size ? pt(font.size) : '',
    color: font.color ?? '',
    fontWeight: font.bold ? '700' : '400',
    fontStyle: font.italic ? 'italic' : 'normal',
    textDecoration: font.underline ? 'underline' : '',
    fontFamily: font.family ? `"${font.family.replace(/["\\]/g, '')}", sans-serif` : '',
  });

  const ALIGN = { ctr: 'center', r: 'right', just: 'justify' };

  function paragraphElement(para, locked) {
    const style = {
      ...fontStyle(para.font),
      textDecoration: '',
      textAlign: ALIGN[para.align] ?? 'left',
      paddingLeft: u(para.margin),
      textIndent: u(para.indent),
      lineHeight: String((para.spacing ?? 1) * 1.2),
      marginTop: pt(para.before),
      marginBottom: pt(para.after),
    };
    const runs = para.runs.map((run) => h('span', { style: fontStyle(run) }, run.text));
    const p = h('div', { class: `pptx-p${locked ? ' locked' : ''}`, 'data-bullet': para.bullet, style }, runs);
    p.style.setProperty('--hang', u(Math.max(0, -para.indent)));
    if (!para.text || para.text.endsWith('\n')) p.append(h('br'));
    return p;
  }

  function paragraph(slide, para, fixed) {
    const p = paragraphElement(para, editing && !fixed && para.locked);
    if (!editing || fixed) return p;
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

  // Formen ohne Lageangabe stehen untereinander.
  const place = (frame) => (frame ? {
    position: 'absolute', left: u(frame.x), top: u(frame.y), width: u(frame.w), height: u(frame.h),
    transform: frame.rot ? `rotate(${frame.rot}deg)` : '',
  } : { position: 'relative' });

  const border = (line) => (line ? `max(1px, ${u(line.width)}) solid ${line.color}` : '');

  function radius(item) {
    if (item.geometry === 'ellipse') return '50%';
    if (item.geometry === 'roundRect' && item.frame) return u(Math.min(item.frame.w, item.frame.h) / 6);
    return '';
  }

  function textBox(slide, item) {
    const [left, top, right, bottom] = item.inset;
    const style = {
      ...place(item.frame),
      background: item.fill ?? '',
      backgroundImage: item.image == null ? (item.fill?.startsWith('linear') ? item.fill : '') : picture(item.image),
      border: border(item.line),
      borderRadius: radius(item),
      padding: [top, right, bottom, left].map(u).join(' '),
      justifyContent: { ctr: 'center', b: 'flex-end' }[item.anchor] ?? 'flex-start',
      whiteSpace: item.wrap ? '' : 'pre',
    };
    return h('div', { class: 'pptx-shape pptx-text', style }, item.paras.map((para) => paragraph(slide, para, item.fixed)));
  }

  function table(slide, item) {
    const cell = (data) => h('td', { colspan: data.cols, rowspan: data.rows, style: { background: data.fill ?? '' } },
      data.paras.map((para) => paragraph(slide, para, item.fixed)));
    const style = { ...place(item.frame), height: '' };
    return h('table', { class: 'pptx-shape', style },
      h('colgroup', {}, item.widths.map((w) => h('col', { style: { width: u(w) } }))),
      h('tbody', {}, item.rows.map((row, i) => h('tr', { style: { height: u(item.heights[i] ?? 0) } }, row.map(cell)))));
  }

  function image(item) {
    const [left, top, right, bottom] = item.crop;
    const wide = 1 - left - right;
    const high = 1 - top - bottom;
    const img = h('img', { src: images[item.image], alt: '', style: {
      width: `${100 / wide}%`, height: `${100 / high}%`, left: `${(-left / wide) * 100}%`, top: `${(-top / high) * 100}%`,
    } });
    const flip = item.frame && (item.frame.flip_h || item.frame.flip_v)
      ? ` scale(${item.frame.flip_h ? -1 : 1}, ${item.frame.flip_v ? -1 : 1})` : '';
    const style = place(item.frame);
    return h('div', { class: 'pptx-shape pptx-image', style: { ...style, transform: `${style.transform ?? ''}${flip}` } }, img);
  }

  function connector(item) {
    const box = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
    box.setAttribute('class', 'pptx-shape pptx-line');
    Object.assign(box.style, place(item.frame));
    const line = document.createElementNS(box.namespaceURI, 'line');
    const [x1, x2] = item.frame?.flip_h ? ['100%', '0'] : ['0', '100%'];
    const [y1, y2] = item.frame?.flip_v ? ['100%', '0'] : ['0', '100%'];
    for (const [name, value] of Object.entries({ x1, y1, x2, y2 })) line.setAttribute(name, value);
    line.style.stroke = item.line.color;
    line.style.strokeWidth = `max(1px, ${u(item.line.width)})`;
    box.append(line);
    return box;
  }

  function chartBox(item) {
    const svg = createPptxChart(item, item.frame);
    // Die Schrift im SVG skaliert über die viewBox mit; ohne Lageangabe braucht es eine Höhe.
    const style = item.frame ? place(item.frame) : { aspectRatio: '16 / 9' };
    return h('div', { class: 'pptx-shape pptx-chart', style }, svg);
  }

  function shape(slide, item) {
    if (item.kind === 'text') return textBox(slide, item);
    if (item.kind === 'table') return table(slide, item);
    if (item.kind === 'image') return image(item);
    if (item.kind === 'connector') return connector(item);
    if (item.kind === 'chart') return chartBox(item);
    return h('div', { class: 'pptx-shape pptx-missing', style: place(item.frame) }, tr('pptx.missing'));
  }

  function slideElement(slide, i) {
    const style = {
      aspectRatio: `${width} / ${height}`,
      background: slide.fill ?? '',
      backgroundImage: slide.image == null ? (slide.fill?.startsWith('linear') ? slide.fill : '') : picture(slide.image),
    };
    return h('section', {},
      h('h4', {}, tr('pptx.slide', i + 1)),
      h('div', { class: 'pptx-slide', style }, slide.shapes.map((item) => shape(i, item))));
  }

  const el = h('div', { class: 'pptx', tabindex: '0' }, slides.map(slideElement));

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
