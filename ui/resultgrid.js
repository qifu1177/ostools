'use strict';
// Markieren und Kopieren in einem Ergebnisraster, wie in einer Tabellenkalkulation (SQLite und PostgreSQL).
window.cellText = (value) => (value === null ? 'NULL' : typeof value === 'object' ? `BLOB (${value.blob} B)` : String(value));

// result liefert { columns, rows } des angezeigten Ergebnisses; more weitere Einträge des Kontextmenüs.
window.bindGrid = (grid, result, more) => {
  const api = window.api;
  let from = null;     // Ecken der Auswahl als [Zeile, Spalte]
  let to = null;
  let dragging = false;
  grid.classList.add('result-grid');

  const area = () => from && {
    top: Math.min(from[0], to[0]), bottom: Math.max(from[0], to[0]),
    left: Math.min(from[1], to[1]), right: Math.max(from[1], to[1]),
  };

  function mark() {
    const a = area();
    [...(grid.querySelector('tbody')?.rows ?? [])].forEach((line, r) => [...line.cells].slice(1).forEach((td, c) => {
      td.classList.toggle('picked', Boolean(a) && r >= a.top && r <= a.bottom && c >= a.left && c <= a.right);
    }));
  }

  // Zeilennummer wählt die Zeile, Spaltenkopf die Spalte, die Ecke alles.
  function pick(cell, extend) {
    if (!result()?.rows.length) return;
    const row = cell.closest('thead') ? null : cell.parentElement.sectionRowIndex;
    const col = cell.cellIndex === 0 ? null : cell.cellIndex - 1;
    const start = extend && from ? from : [row ?? 0, col ?? 0];
    from = [row === null ? 0 : start[0], col === null ? 0 : start[1]];
    to = [row ?? result().rows.length - 1, col ?? result().columns.length - 1];
    mark();
  }

  const plain = (value) => (value === null ? '' : window.cellText(value));
  // Wie beim Einfügen in Tabellenprogramme üblich: Tabulator trennt, Sonderfälle in Anführungszeichen.
  const field = (value) => (/[\t\r\n"]/.test(plain(value)) ? `"${plain(value).replaceAll('"', '""')}"` : plain(value));

  // Ohne Auswahl wird das ganze angezeigte Ergebnis kopiert.
  function copy(headers) {
    const shown = result();
    if (!shown?.columns.length) return;
    const a = area() ?? { top: 0, bottom: shown.rows.length - 1, left: 0, right: shown.columns.length - 1 };
    const cut = (list) => list.slice(a.left, a.right + 1);
    const rows = shown.rows.slice(a.top, a.bottom + 1).map(cut);
    const lines = headers ? [cut(shown.columns), ...rows] : rows;
    // Ein einzelnes Feld kommt unverändert in die Zwischenablage.
    const single = lines.length === 1 && lines[0].length === 1;
    const text = lines.map((line) => line.map(single ? plain : field).join('\t')).join('\n');
    api.copyText(text).then(() => toast(tr('sqlite.copied', rows.length))).catch((e) => toast(tr(e.message)));
  }

  grid.addEventListener('mousedown', (e) => {
    const cell = e.target.closest('th, td');
    if (!cell || e.button !== 0 || (api.platform === 'darwin' && e.ctrlKey)) return;
    e.preventDefault(); // sonst markiert der Browser zusätzlich Text
    grid.focus({ preventScroll: true });
    dragging = true;
    window.addEventListener('mouseup', () => { dragging = false; }, { once: true });
    pick(cell, e.shiftKey);
  });
  grid.addEventListener('mouseover', (e) => {
    const cell = e.target.closest('th, td');
    if (dragging && cell) pick(cell, true);
  });
  grid.addEventListener('contextmenu', (e) => {
    const cell = e.target.closest('th, td');
    if (!cell || !result()) return;
    e.preventDefault();
    if (!cell.classList.contains('picked')) pick(cell, false);
    const run = (headers) => () => { copy(headers); grid.focus({ preventScroll: true }); };
    openMenu(e.clientX, e.clientY, [
      { label: tr('files.copy'), key: `${tr('key.ctrl')}+C`, disabled: !from, run: run(false) },
      { label: tr('sqlite.copyHeaders'), run: run(true) },
      '-',
      ...more(),
    ]);
  });
  grid.addEventListener('keydown', (e) => {
    if (!(api.platform === 'darwin' ? e.metaKey : e.ctrlKey)) return;
    const key = e.key.toLowerCase();
    if (key === 'c' && from) { e.preventDefault(); copy(false); }
    const corner = grid.querySelector('thead th');
    if (key === 'a' && corner) { e.preventDefault(); pick(corner, false); }
  });

  return { area, copy, clear() { from = to = null; } };
};
