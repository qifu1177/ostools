'use strict';
// Tabellenansicht für Excel-Dateien: Blätter als Raster, beim Bearbeiten ist jede Zelle ein Eingabefeld.
// Blätter in der Form von xlsx::Sheet; `changes()` liefert die Form von xlsx_edit::Change.
window.createXlsxView = (sheets, { editing, start = 0, startPage = 0, startColPage = 0, changed = () => {}, onShow = () => {} }) => {
  // Alles auf einmal würde die Oberfläche ausbremsen; je Seite höchstens so viele Zeilen, Spalten bzw. Rasterfelder.
  const PAGE_COLS = 100;
  const PAGE_ROWS = 1000;
  const PAGE_CELLS = 20_000;
  const edits = new Map(); // "Blatt,Zeile,Spalte" → { sheet, row, col, value }
  const grid = h('div', { class: 'xlsx-grid', tabindex: '0' });
  const tabs = h('div', { class: 'xlsx-tabs', role: 'tablist' });
  const note = h('p', { class: 'xlsx-note', role: 'status' });
  const prev = iconBtn('up', 'xlsx.prevRows', () => turn(page - 1), 'ib');
  const next = iconBtn('down', 'xlsx.nextRows', () => turn(page + 1), 'ib');
  const ranges = h('select', { 'aria-label': tr('xlsx.rows'), title: tr('xlsx.rows'), onchange: () => turn(Number(ranges.value)) });
  const rowPager = h('span', {}, prev, ranges, next);
  const prevCols = iconBtn('back', 'xlsx.prevCols', () => turn(page, colPage - 1), 'ib');
  const nextCols = iconBtn('fwd', 'xlsx.nextCols', () => turn(page, colPage + 1), 'ib');
  const colRanges = h('select', { 'aria-label': tr('xlsx.cols'), title: tr('xlsx.cols'), onchange: () => turn(page, Number(colRanges.value)) });
  const colPager = h('span', {}, prevCols, colRanges, nextCols);
  const pager = h('div', { class: 'xlsx-pager' }, rowPager, colPager);
  const el = h('div', { class: 'xlsx' }, note, grid, pager, tabs);
  let active = Math.min(start, sheets.length - 1);
  let page = 0;
  let colPage = 0;
  let cells = new Map(); // Zellen des gezeigten Blatts
  let found = new Set(); // Suchtreffer als "Blatt,Zeile,Spalte"
  let current = null;    // angesprungener Treffer

  const pageSize = () => Math.min(PAGE_ROWS, Math.floor(PAGE_CELLS / Math.min(PAGE_COLS, sheets[active].cols)));
  const pageCount = () => Math.max(1, Math.ceil(sheets[active].rows / pageSize()));
  const colPageCount = () => Math.max(1, Math.ceil(sheets[active].cols / PAGE_COLS));

  const columnName = (col) => (col < 26 ? '' : columnName(Math.floor(col / 26) - 1)) + String.fromCharCode(65 + (col % 26));

  // `at`/`atCol` ist die Stelle im Raster; sie weicht von `row`/`col` ab, wenn eine verbundene Zelle über den Seitenanfang reicht.
  function cellNode(sheet, row, col, data, at, atCol) {
    const key = `${active},${row},${col}`;
    const shown = data?.text ?? '';
    const raw = data?.input ?? shown;
    const value = () => edits.get(key)?.value;
    const open = editing && !sheet.protected && !data?.locked;
    const classes = [data?.number && 'number', data?.formula && 'formula', editing && !open && 'locked', edits.has(key) && 'edited'];
    const td = h('td', { class: classes.filter(Boolean).join(' '), title: data?.input, 'data-row': at, 'data-col': atCol }, value() ?? shown);
    if (!open) return td;
    td.setAttribute('contenteditable', 'plaintext-only');
    td.setAttribute('aria-label', `${columnName(col)}${row + 1}`);
    const record = (text) => {
      if (text === raw) edits.delete(key); else edits.set(key, { sheet: active, row, col, value: text });
      td.classList.toggle('edited', edits.has(key));
      changed();
    };
    // Im Feld steht die Formel, sonst ihr Ergebnis.
    td.addEventListener('focus', () => { if (value() === undefined && raw !== shown) td.textContent = raw; });
    td.addEventListener('blur', () => { td.textContent = value() ?? shown; });
    td.addEventListener('input', () => record(td.textContent));
    td.addEventListener('keydown', (e) => {
      if (e.isComposing) return;
      if (e.key === 'Enter') { e.preventDefault(); move(td, e.shiftKey ? -1 : 1); }
      else if (e.key === 'Escape' && edits.has(key)) { e.preventDefault(); e.stopPropagation(); td.textContent = raw; record(raw); }
    });
    return td;
  }

  // Nächste bearbeitbare Zelle darüber oder darunter, auch auf der Nachbarseite.
  function move(from, step) {
    const { rows } = sheets[active];
    const { row: at, col } = from.dataset;
    const back = page;
    const find = (row) => $(`td[contenteditable][data-row="${row}"][data-col="${col}"]`, grid);
    for (let row = Number(at) + step; row >= 0 && row < rows; row += step) {
      const wanted = Math.floor(row / pageSize());
      if (Math.abs(wanted - back) > 1) break;
      if (wanted !== page) turn(wanted);
      const next = find(row);
      if (next) { next.focus(); return; }
    }
    if (page !== back) { turn(back); find(at)?.focus(); }
  }

  function table(sheet, first, end, left, right) {
    const spans = new Map();
    const covered = new Set();
    for (const [row, col, height, width] of sheet.merges) {
      // Nur der Teil auf dieser Seite.
      const top = Math.max(row, first);
      const bottom = Math.min(row + height, end);
      const from = Math.max(col, left);
      const to = Math.min(col + width, right);
      if (top >= bottom || from >= to) continue;
      spans.set(`${top},${from}`, { row, col, height: bottom - top, width: to - from });
      for (let r = top; r < bottom; r++) for (let c = from; c < to; c++) if (r !== top || c !== from) covered.add(`${r},${c}`);
    }
    const cols = Array.from({ length: right - left }, (_, i) => left + i);
    const line = (at) => h('tr', {}, h('th', { scope: 'row' }, String(at + 1)), cols.filter((col) => !covered.has(`${at},${col}`)).map((col) => {
      const span = spans.get(`${at},${col}`);
      const row = span?.row ?? at;
      const origin = span?.col ?? col;
      const td = cellNode(sheet, row, origin, cells.get(`${row},${origin}`), at, col);
      if (span) { td.rowSpan = span.height; td.colSpan = span.width; }
      return td;
    }));
    return h('table', {},
      h('thead', {}, h('tr', {}, h('th'), cols.map((col) => h('th', { scope: 'col' }, columnName(col))))),
      h('tbody', {}, Array.from({ length: end - first }, (_, i) => line(first + i))));
  }

  const keyOf = (hit) => `${hit.sheet},${hit.row},${hit.col}`;
  const cellAt = (row, col) => $(`td[data-row="${row}"][data-col="${col}"]`, grid);

  // Markiert die Treffer auf der gezeigten Seite.
  function paint() {
    for (const td of grid.querySelectorAll('td.find-hit')) td.classList.remove('find-hit', 'current');
    for (const key of found) {
      const [index, row, col] = key.split(',').map(Number);
      if (index === active) cellAt(row, col)?.classList.add('find-hit', ...(key === current ? ['current'] : []));
    }
  }

  // Treffer in allen Blättern, zeilenweise, im angezeigten bzw. geänderten Zelltext.
  function search(matches, limit) {
    const hits = [];
    for (const [index, sheet] of sheets.entries()) {
      const texts = new Map(sheet.cells.map((c) => [`${c.row},${c.col}`, c]));
      for (const e of edits.values()) if (e.sheet === index) texts.set(`${e.row},${e.col}`, { row: e.row, col: e.col, text: e.value });
      // Neu gefüllte Zellen hängen hinten an und gehören an ihren Platz.
      const list = [...texts.values()].sort((a, b) => a.row - b.row || a.col - b.col);
      for (const { row, col, text } of list) {
        if (!text || !matches(text, 1).length) continue;
        // Von verbundenen Zellen überdeckter Inhalt ist nicht zu sehen.
        const hidden = sheet.merges.some(([r, c, height, width]) => row >= r && row < r + height && col >= c && col < c + width && (row !== r || col !== c));
        if (!hidden && hits.push({ sheet: index, row, col }) >= limit) return hits;
      }
    }
    return hits;
  }

  function mark(hits, cur) {
    found = new Set(hits.map(keyOf));
    current = hits[cur] ? keyOf(hits[cur]) : null;
    paint();
  }

  // Wechselt zu Blatt und Seite des Treffers und rollt ihn ins Bild.
  function reveal({ sheet, row, col }) {
    if (sheet !== active) show(sheet);
    const to = Math.floor(row / pageSize());
    const toCol = Math.floor(col / PAGE_COLS);
    if (to !== page || toCol !== colPage) turn(to, toCol);
    cellAt(row, col)?.scrollIntoView({ block: 'nearest', inline: 'nearest' });
  }

  function turn(to, toCol = colPage) {
    const sheet = sheets[active];
    const size = pageSize();
    const sideways = toCol !== colPage;
    const { scrollLeft, scrollTop } = grid;
    page = Math.max(0, Math.min(to, pageCount() - 1));
    colPage = Math.max(0, Math.min(toCol, colPageCount() - 1));
    onShow(active, page, colPage);
    grid.replaceChildren(table(sheet, page * size, Math.min(sheet.rows, (page + 1) * size), colPage * PAGE_COLS, Math.min(sheet.cols, (colPage + 1) * PAGE_COLS)));
    // Beim Blättern bleibt die Position in der anderen Richtung.
    grid.scrollTo(sideways ? 0 : scrollLeft, sideways ? scrollTop : 0);
    ranges.value = String(page);
    prev.disabled = page === 0;
    next.disabled = page === pageCount() - 1;
    colRanges.value = String(colPage);
    prevCols.disabled = colPage === 0;
    nextCols.disabled = colPage === colPageCount() - 1;
    paint();
  }

  function show(index, at = 0, atCol = 0) {
    active = index;
    const sheet = sheets[index];
    cells = new Map(sheet.cells.map((c) => [`${c.row},${c.col}`, c]));
    const size = pageSize();
    ranges.replaceChildren(...Array.from({ length: pageCount() }, (_, i) =>
      h('option', { value: i }, `${i * size + 1}–${Math.min(sheet.rows, (i + 1) * size)}`)));
    colRanges.replaceChildren(...Array.from({ length: colPageCount() }, (_, i) =>
      h('option', { value: i }, `${columnName(i * PAGE_COLS)}–${columnName(Math.min(sheet.cols, (i + 1) * PAGE_COLS) - 1)}`)));
    rowPager.hidden = pageCount() === 1;
    colPager.hidden = colPageCount() === 1;
    pager.hidden = rowPager.hidden && colPager.hidden;
    turn(at, atCol);
    grid.scrollTo(0, 0);
    [...tabs.children].forEach((tab, i) => tab.setAttribute('aria-selected', String(i === index)));
    const notes = [sheet.truncated && tr('xlsx.truncated'), editing && tr(sheet.protected ? 'xlsx.protected' : 'xlsx.formulas')].filter(Boolean);
    note.textContent = notes.join(' ');
    note.hidden = !notes.length;
  }

  tabs.append(...sheets.map((sheet, i) => h('button', { type: 'button', role: 'tab', onclick: () => show(i) }, sheet.name)));
  show(active, startPage, startColPage);
  el.finder = { search, mark, reveal }; // für ui/find.js

  return { el, changes: () => [...edits.values()], dirty: () => edits.size > 0 };
};
