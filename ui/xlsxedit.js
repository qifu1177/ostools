'use strict';
// Tabellenansicht für Excel-Dateien: Blätter als Raster, beim Bearbeiten ist jede Zelle ein Eingabefeld.
// Blätter in der Form von xlsx::Sheet; `changes()` liefert die Form von xlsx_edit::Change.
window.createXlsxView = (sheets, { editing, start = 0, startPage = 0, changed = () => {}, onShow = () => {} }) => {
  // Alle Zeilen auf einmal würden die Oberfläche ausbremsen; je Seite höchstens so viele Zeilen bzw. Rasterfelder.
  const PAGE_ROWS = 1000;
  const PAGE_CELLS = 20_000;
  const edits = new Map(); // "Blatt,Zeile,Spalte" → { sheet, row, col, value }
  const grid = h('div', { class: 'xlsx-grid', tabindex: '0' });
  const tabs = h('div', { class: 'xlsx-tabs', role: 'tablist' });
  const note = h('p', { class: 'xlsx-note', role: 'status' });
  const prev = iconBtn('up', 'xlsx.prevRows', () => turn(page - 1), 'ib');
  const next = iconBtn('down', 'xlsx.nextRows', () => turn(page + 1), 'ib');
  const ranges = h('select', { 'aria-label': tr('xlsx.rows'), title: tr('xlsx.rows'), onchange: () => turn(Number(ranges.value)) });
  const pager = h('div', { class: 'xlsx-pager' }, prev, ranges, next);
  const el = h('div', { class: 'xlsx' }, note, grid, pager, tabs);
  let active = Math.min(start, sheets.length - 1);
  let page = 0;
  let cells = new Map(); // Zellen des gezeigten Blatts

  const pageSize = () => Math.min(PAGE_ROWS, Math.floor(PAGE_CELLS / sheets[active].cols));
  const pageCount = () => Math.max(1, Math.ceil(sheets[active].rows / pageSize()));

  const columnName = (col) => (col < 26 ? '' : columnName(Math.floor(col / 26) - 1)) + String.fromCharCode(65 + (col % 26));

  // `at` ist die Zeile im Raster; sie weicht von `row` ab, wenn eine verbundene Zelle über den Seitenanfang reicht.
  function cellNode(sheet, row, col, data, at) {
    const key = `${active},${row},${col}`;
    const shown = data?.text ?? '';
    const raw = data?.input ?? shown;
    const value = () => edits.get(key)?.value;
    const open = editing && !sheet.protected && !data?.locked;
    const classes = [data?.number && 'number', data?.formula && 'formula', editing && !open && 'locked', edits.has(key) && 'edited'];
    const td = h('td', { class: classes.filter(Boolean).join(' '), title: data?.input, 'data-row': at, 'data-col': col }, value() ?? shown);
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

  function table(sheet, first, end) {
    const spans = new Map();
    const covered = new Set();
    for (const [row, col, height, width] of sheet.merges) {
      // Nur der Teil auf dieser Seite.
      const top = Math.max(row, first);
      const bottom = Math.min(row + height, end);
      if (top >= bottom) continue;
      spans.set(`${top},${col}`, { row, height: bottom - top, width });
      for (let r = top; r < bottom; r++) for (let c = col; c < col + width; c++) if (r !== top || c !== col) covered.add(`${r},${c}`);
    }
    const cols = [...Array(sheet.cols).keys()];
    const line = (at) => h('tr', {}, h('th', { scope: 'row' }, String(at + 1)), cols.filter((col) => !covered.has(`${at},${col}`)).map((col) => {
      const span = spans.get(`${at},${col}`);
      const row = span?.row ?? at;
      const td = cellNode(sheet, row, col, cells.get(`${row},${col}`), at);
      if (span) { td.rowSpan = span.height; td.colSpan = span.width; }
      return td;
    }));
    return h('table', {},
      h('thead', {}, h('tr', {}, h('th'), cols.map((col) => h('th', { scope: 'col' }, columnName(col))))),
      h('tbody', {}, Array.from({ length: end - first }, (_, i) => line(first + i))));
  }

  function turn(to) {
    const sheet = sheets[active];
    const size = pageSize();
    page = Math.max(0, Math.min(to, pageCount() - 1));
    onShow(active, page);
    grid.replaceChildren(table(sheet, page * size, Math.min(sheet.rows, (page + 1) * size)));
    grid.scrollTo(grid.scrollLeft, 0);
    ranges.value = String(page);
    prev.disabled = page === 0;
    next.disabled = page === pageCount() - 1;
  }

  function show(index, at = 0) {
    active = index;
    const sheet = sheets[index];
    cells = new Map(sheet.cells.map((c) => [`${c.row},${c.col}`, c]));
    const size = pageSize();
    ranges.replaceChildren(...Array.from({ length: pageCount() }, (_, i) =>
      h('option', { value: i }, `${i * size + 1}–${Math.min(sheet.rows, (i + 1) * size)}`)));
    pager.hidden = pageCount() === 1;
    turn(at);
    grid.scrollTo(0, 0);
    [...tabs.children].forEach((tab, i) => tab.setAttribute('aria-selected', String(i === index)));
    const notes = [sheet.truncated && tr('xlsx.truncated'), editing && tr(sheet.protected ? 'xlsx.protected' : 'xlsx.formulas')].filter(Boolean);
    note.textContent = notes.join(' ');
    note.hidden = !notes.length;
  }

  tabs.append(...sheets.map((sheet, i) => h('button', { type: 'button', role: 'tab', onclick: () => show(i) }, sheet.name)));
  show(active, startPage);

  return { el, changes: () => [...edits.values()], dirty: () => edits.size > 0 };
};
