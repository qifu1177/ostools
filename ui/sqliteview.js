'use strict';
// SQLite-Ansicht der Vorschau: Tabelle wählen oder SQL eingeben (Backend: src/sqlite.rs).
// Gelesen wird ohne Rückfrage; vor jeder Änderung an der Datenbank wird gefragt.
window.createSqliteView = (path, name, first) => {
  const api = window.api;
  let tables = first;
  let job = null;      // Kennung der laufenden Abfrage
  let writing = false;
  let busy = false;
  let alive = true;
  let result = null;   // das angezeigte Ergebnis
  let from = null;     // Ecken der Auswahl als [Zeile, Spalte]
  let to = null;

  const picker = h('select', { 'data-i18n-aria': 'sqlite.table', onchange: () => choose() });
  const columns = h('p', { class: 'sqlite-columns' });
  const input = h('textarea', { rows: '4', spellcheck: 'false', autocapitalize: 'off', 'data-i18n-aria': 'sqlite.sql', 'data-i18n-placeholder': 'sqlite.sql' });
  const go = iconBtn('play', 'sqlite.run', () => run(), 'ib primary');
  const stop = iconBtn('stop', 'dialog.cancel', () => api.cancel(job).catch(() => {}), 'ib');
  const csv = iconBtn('save', 'sqlite.export', () => exportCsv(), 'ib');
  const take = iconBtn('copy', 'sqlite.copy', () => copy(true), 'ib');
  const make = iconBtn('lines', 'sqlite.script', () => {
    const at = make.getBoundingClientRect();
    openMenu(at.left, at.bottom + 2, scripts());
  }, 'ib');
  const note = h('p', { class: 'sqlite-note', role: 'status' });
  const grid = h('div', { class: 'xlsx-grid', tabindex: '0' });
  const el = h('div', { class: 'sqlite' },
    h('div', { class: 'sqlite-bar' }, picker, go, take, make, csv, stop), columns, input, note, grid);
  stop.disabled = take.disabled = make.disabled = true;

  input.addEventListener('keydown', (e) => {
    if (e.key === 'Enter' && (e.metaKey || e.ctrlKey) && !e.isComposing) { e.preventDefault(); run(); }
  });

  // Bezeichner in Anführungszeichen, damit auch Leerzeichen und Schlüsselwörter gehen.
  const quote = (id) => `"${id.replaceAll('"', '""')}"`;
  const chosen = () => tables.find((t) => t.name === picker.value);

  function list() {
    const before = picker.value;
    picker.replaceChildren(
      h('option', { value: '', 'data-i18n': tables.length ? 'sqlite.choose' : 'sqlite.empty' }),
      ...tables.map((t) => h('option', { value: t.name }, t.view ? `${t.name} (View)` : t.name)));
    picker.value = tables.some((t) => t.name === before) ? before : '';
    translate(picker);
    describe();
  }

  function describe() {
    const table = chosen();
    columns.textContent = (table?.columns ?? []).map((c) => [c.name, c.kind, c.key ? '(PK)' : ''].filter(Boolean).join(' ')).join(', ');
    columns.hidden = !columns.textContent;
  }

  function choose() {
    describe();
    if (!chosen() || busy) return;
    input.value = `SELECT * FROM ${quote(picker.value)};`;
    run();
  }

  async function refresh() {
    try {
      const next = await api.preview.sqliteSchema(path);
      if (alive) { tables = next; list(); }
    } catch (e) { if (alive) note.textContent = tr(e.message); }
  }

  const shown = (value) => (value === null ? 'NULL' : typeof value === 'object' ? `BLOB (${value.blob} B)` : String(value));

  // Markieren und Kopieren im Ergebnis, wie in einer Tabellenkalkulation.
  function reset(answer) {
    result = answer; from = to = null;
    take.disabled = !answer?.columns.length;
    // Skripte lesen das Ergebnis erneut; das geht nicht, wenn das SQL etwas ändert.
    make.disabled = !answer?.rows.length || answer.wrote;
  }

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
    if (!result?.rows.length) return;
    const row = cell.closest('thead') ? null : cell.parentElement.sectionRowIndex;
    const col = cell.cellIndex === 0 ? null : cell.cellIndex - 1;
    const start = extend && from ? from : [row ?? 0, col ?? 0];
    from = [row === null ? 0 : start[0], col === null ? 0 : start[1]];
    to = [row ?? result.rows.length - 1, col ?? result.columns.length - 1];
    mark();
  }

  const plain = (value) => (value === null ? '' : shown(value));
  // Wie beim Einfügen in Tabellenprogramme üblich: Tabulator trennt, Sonderfälle in Anführungszeichen.
  const field = (value) => (/[\t\r\n"]/.test(plain(value)) ? quote(plain(value)) : plain(value));

  // Ohne Auswahl wird das ganze angezeigte Ergebnis kopiert.
  function copy(headers) {
    if (!result?.columns.length) return;
    const a = area() ?? { top: 0, bottom: result.rows.length - 1, left: 0, right: result.columns.length - 1 };
    const cut = (list) => list.slice(a.left, a.right + 1);
    const rows = result.rows.slice(a.top, a.bottom + 1).map(cut);
    const lines = headers ? [cut(result.columns), ...rows] : rows;
    // Ein einzelnes Feld kommt unverändert in die Zwischenablage.
    const single = lines.length === 1 && lines[0].length === 1;
    const text = lines.map((line) => line.map(single ? plain : field).join('\t')).join('\n');
    api.copyText(text).then(() => toast(tr('sqlite.copied', rows.length))).catch((e) => toast(tr(e.message)));
  }

  const scripts = () => ['insert', 'update', 'delete'].map((kind) => (
    { label: tr(`sqlite.script.${kind}`), disabled: make.disabled || busy, run: () => script(kind) }));

  // Schreibt das Skript für die markierten Zeilen (ohne Markierung: alle) ins SQL-Feld, ohne es auszuführen.
  async function script(kind) {
    if (busy || !result?.rows.length) return;
    const a = area() ?? { top: 0, bottom: result.rows.length - 1 };
    const rows = result.rows.slice(a.top, a.bottom + 1);
    const { sql } = result;
    busy = true; go.disabled = csv.disabled = true; stop.disabled = false;
    job = crypto.randomUUID();
    note.textContent = tr('sqlite.running');
    try {
      const text = await api.preview.sqliteScript(job, path, sql, kind, a.top, rows);
      if (!alive) return;
      input.value = text;
      input.focus();
      input.setSelectionRange(0, 0);
      input.scrollTop = 0;
      note.textContent = tr('sqlite.scripted', rows.length);
    } catch (e) {
      note.textContent = tr(e.message);
    } finally {
      busy = false; go.disabled = csv.disabled = false; stop.disabled = true;
    }
  }

  let dragging = false;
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
    if (!cell || !result) return;
    e.preventDefault();
    if (!cell.classList.contains('picked')) pick(cell, false);
    const run = (headers) => () => { copy(headers); grid.focus({ preventScroll: true }); };
    openMenu(e.clientX, e.clientY, [
      { label: tr('files.copy'), key: `${tr('key.ctrl')}+C`, disabled: !from, run: run(false) },
      { label: tr('sqlite.copyHeaders'), run: run(true) },
      '-',
      ...scripts(),
    ]);
  });
  grid.addEventListener('keydown', (e) => {
    if (!(api.platform === 'darwin' ? e.metaKey : e.ctrlKey)) return;
    const key = e.key.toLowerCase();
    if (key === 'c' && from) { e.preventDefault(); copy(false); }
    const corner = grid.querySelector('thead th');
    if (key === 'a' && corner) { e.preventDefault(); pick(corner, false); }
  });

  function show(answer, sql) {
    reset({ ...answer, sql });
    const head = h('tr', {}, h('th'), answer.columns.map((c) => h('th', { scope: 'col' }, c)));
    const body = answer.rows.map((row, i) => h('tr', {}, h('th', { scope: 'row' }, String(i + 1)),
      row.map((value) => h('td', { class: value === null ? 'null' : typeof value === 'number' ? 'number' : '', title: typeof value === 'string' ? value : null }, shown(value)))));
    grid.replaceChildren(...(answer.columns.length ? [h('table', {}, h('thead', {}, head), h('tbody', {}, body))] : []));
    grid.scrollTo(0, 0);
    const parts = [
      answer.columns.length && tr('sqlite.rows', answer.rows.length),
      answer.truncated && tr('sqlite.truncated'),
      answer.wrote && tr('sqlite.changes', answer.changes),
    ].filter(Boolean);
    note.textContent = parts.join(' · ') || tr('sqlite.done');
  }

  function send(sql, write) {
    job = crypto.randomUUID();
    writing = write;
    stop.disabled = false;
    note.textContent = tr('sqlite.running');
    return api.preview.sqliteQuery(job, path, sql, write).finally(() => { stop.disabled = true; });
  }

  async function run() {
    const sql = input.value;
    if (busy || !sql.trim()) return;
    busy = true; go.disabled = csv.disabled = true;
    grid.replaceChildren();
    reset(null);
    try {
      let answer;
      try {
        answer = await send(sql, false);
      } catch (e) {
        if (e.message !== 'err.sqlite_readonly' || !alive) throw e;
        note.textContent = '';
        const ok = await ask({ title: tr('sqlite.writeTitle', name), body: tr('sqlite.writeBody'), buttons: [{ label: tr('sqlite.run'), value: 'ok', kind: 'danger' }] });
        if (ok !== 'ok' || !alive) { note.textContent = tr(e.message); return; }
        answer = await send(sql, true);
      }
      show(answer, sql);
    } catch (e) {
      note.textContent = tr(e.message);
    } finally {
      busy = false; go.disabled = csv.disabled = false;
      // Auch nach einem Fehler: Frühere Anweisungen können schon gewirkt haben.
      if (writing && alive) { writing = false; refresh(); }
    }
  }

  // Führt das SQL erneut aus (nur lesend) und speichert das ganze Ergebnis neben der Datenbank.
  async function exportCsv() {
    const sql = input.value;
    if (busy || !sql.trim()) return;
    busy = true; go.disabled = csv.disabled = true; stop.disabled = false;
    job = crypto.randomUUID();
    note.textContent = tr('sqlite.running');
    try {
      const done = await api.preview.sqliteExport(job, path, sql);
      note.textContent = tr('sqlite.exported', done.name, done.rows);
    } catch (e) {
      note.textContent = tr(e.message);
    } finally {
      busy = false; go.disabled = csv.disabled = false; stop.disabled = true;
    }
  }

  list();
  translate(el);
  return {
    el,
    refresh,
    // Beim Verlassen: Lesen abbrechen; eine Änderung läuft zu Ende.
    close() { alive = false; if (busy && !writing) api.cancel(job).catch(() => {}); },
  };
};
