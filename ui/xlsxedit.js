'use strict';
// Tabellenansicht für Excel-Dateien: Blätter als Raster, beim Bearbeiten ist jede Zelle ein Eingabefeld.
// Blätter in der Form von xlsx::Sheet; `changes()` liefert die Form von xlsx_edit::Change.
window.createXlsxView = (sheets, { editing, start = 0, changed = () => {}, onSheet = () => {} }) => {
  const edits = new Map(); // "Blatt,Zeile,Spalte" → { sheet, row, col, value }
  const grid = h('div', { class: 'xlsx-grid', tabindex: '0' });
  const tabs = h('div', { class: 'xlsx-tabs', role: 'tablist' });
  const note = h('p', { class: 'xlsx-note', role: 'status' });
  const el = h('div', { class: 'xlsx' }, note, grid, tabs);
  let active = Math.min(start, sheets.length - 1);

  const columnName = (col) => (col < 26 ? '' : columnName(Math.floor(col / 26) - 1)) + String.fromCharCode(65 + (col % 26));

  function cellNode(sheet, row, col, data) {
    const key = `${active},${row},${col}`;
    const shown = data?.text ?? '';
    const raw = data?.input ?? shown;
    const value = () => edits.get(key)?.value;
    const open = editing && !sheet.protected && !data?.locked;
    const classes = [data?.number && 'number', data?.formula && 'formula', editing && !open && 'locked', edits.has(key) && 'edited'];
    const td = h('td', { class: classes.filter(Boolean).join(' '), title: data?.input, 'data-row': row, 'data-col': col }, value() ?? shown);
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

  // Nächste bearbeitbare Zelle darüber oder darunter.
  function move(from, step) {
    const { rows } = sheets[active];
    for (let row = Number(from.dataset.row) + step; row >= 0 && row < rows; row += step) {
      const next = $(`td[contenteditable][data-row="${row}"][data-col="${from.dataset.col}"]`, grid);
      if (next) { next.focus(); return; }
    }
  }

  function table(sheet) {
    const cells = new Map(sheet.cells.map((c) => [`${c.row},${c.col}`, c]));
    const spans = new Map();
    const covered = new Set();
    for (const [row, col, height, width] of sheet.merges) {
      spans.set(`${row},${col}`, [height, width]);
      for (let r = row; r < row + height; r++) for (let c = col; c < col + width; c++) if (r !== row || c !== col) covered.add(`${r},${c}`);
    }
    const cols = [...Array(sheet.cols).keys()];
    const line = (row) => h('tr', {}, h('th', { scope: 'row' }, String(row + 1)), cols.filter((col) => !covered.has(`${row},${col}`)).map((col) => {
      const td = cellNode(sheet, row, col, cells.get(`${row},${col}`));
      const span = spans.get(`${row},${col}`);
      if (span) { td.rowSpan = span[0]; td.colSpan = span[1]; }
      return td;
    }));
    return h('table', {},
      h('thead', {}, h('tr', {}, h('th'), cols.map((col) => h('th', { scope: 'col' }, columnName(col))))),
      h('tbody', {}, [...Array(sheet.rows).keys()].map(line)));
  }

  function show(index) {
    active = index;
    onSheet(index);
    const sheet = sheets[index];
    grid.replaceChildren(table(sheet));
    grid.scrollTo(0, 0);
    [...tabs.children].forEach((tab, i) => tab.setAttribute('aria-selected', String(i === index)));
    const notes = [sheet.truncated && tr('xlsx.truncated'), editing && tr(sheet.protected ? 'xlsx.protected' : 'xlsx.formulas')].filter(Boolean);
    note.textContent = notes.join(' ');
    note.hidden = !notes.length;
  }

  tabs.append(...sheets.map((sheet, i) => h('button', { type: 'button', role: 'tab', onclick: () => show(i) }, sheet.name)));
  show(active);

  return { el, changes: () => [...edits.values()], dirty: () => edits.size > 0 };
};
