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

  const picker = h('select', { 'data-i18n-aria': 'sqlite.table', onchange: () => choose() });
  const columns = h('p', { class: 'sqlite-columns' });
  const input = h('textarea', { rows: '4', spellcheck: 'false', autocapitalize: 'off', 'data-i18n-aria': 'sqlite.sql', 'data-i18n-placeholder': 'sqlite.sql' });
  const go = iconBtn('play', 'sqlite.run', () => run(), 'ib primary');
  const stop = iconBtn('stop', 'dialog.cancel', () => api.cancel(job).catch(() => {}), 'ib');
  const csv = iconBtn('save', 'sqlite.export', () => exportCsv(), 'ib');
  const take = iconBtn('copy', 'sqlite.copy', () => sel.copy(true), 'ib');
  const make = iconBtn('lines', 'sqlite.script', () => {
    const at = make.getBoundingClientRect();
    openMenu(at.left, at.bottom + 2, scripts());
  }, 'ib');
  const note = h('p', { class: 'sqlite-note', role: 'status' });
  const grid = h('div', { class: 'xlsx-grid', tabindex: '0' });
  const el = h('div', { class: 'sqlite' },
    h('div', { class: 'sqlite-bar' }, picker, go, take, make, csv, stop), columns, input, note, grid);
  stop.disabled = take.disabled = make.disabled = true;
  const sel = window.bindGrid(grid, () => result, () => scripts());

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
    input.value = `SELECT * FROM ${quote(picker.value)} LIMIT 100;`;
    run();
  }

  async function refresh() {
    try {
      const next = await api.preview.sqliteSchema(path);
      if (alive) { tables = next; list(); }
    } catch (e) { if (alive) note.textContent = tr(e.message); }
  }

  function reset(answer) {
    result = answer;
    sel.clear();
    take.disabled = !answer?.columns.length;
    // Skripte lesen das Ergebnis erneut; das geht nicht, wenn das SQL etwas ändert.
    make.disabled = !answer?.rows.length || answer.wrote;
  }

  const scripts = () => ['insert', 'update', 'delete'].map((kind) => (
    { label: tr(`sqlite.script.${kind}`), disabled: make.disabled || busy, run: () => script(kind) }));

  // Schreibt das Skript für die markierten Zeilen (ohne Markierung: alle) ins SQL-Feld, ohne es auszuführen.
  async function script(kind) {
    if (busy || !result?.rows.length) return;
    const a = sel.area() ?? { top: 0, bottom: result.rows.length - 1 };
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

  function show(answer, sql) {
    reset({ ...answer, sql });
    const head = h('tr', {}, h('th'), answer.columns.map((c) => h('th', { scope: 'col' }, c)));
    const body = answer.rows.map((row, i) => h('tr', {}, h('th', { scope: 'row' }, String(i + 1)),
      row.map((value) => h('td', { class: value === null ? 'null' : typeof value === 'number' ? 'number' : '', title: typeof value === 'string' ? value : null }, window.cellText(value)))));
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
