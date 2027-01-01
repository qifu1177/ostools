'use strict';
// PostgreSQL: Verbinden, Datenbankstruktur ansehen und SQL-Skripte ausführen (Backend: src/postgres.rs).
(() => {
  const api = window.api;
  const MAX_FILE = 5 * 1024 * 1024;
  const TLS = ['disable', 'prefer', 'verify'];
  let job = null;     // Kennung des laufenden Skripts
  let outcome = null; // das angezeigte Ergebnis
  let error = null;   // oder die angezeigte Meldung
  let tables = null;  // Struktur der verbundenen Datenbank
  const opened = new Map(); // auf- oder zugeklappt, bleibt beim Neuladen erhalten

  const input = (key, props = {}) => h('input', { spellcheck: 'false', autocapitalize: 'off', autocomplete: 'off', 'data-i18n-aria': key, ...props });
  const fields = {
    host: input('pg.host', { required: true }),
    port: input('pg.port', { type: 'number', min: '1', max: '65535', required: true }),
    database: input('pg.database'),
    user: input('pg.user', { required: true }),
    // Wird nie gespeichert.
    password: input('pg.password', { type: 'password' }),
    tls: h('select', { 'data-i18n-aria': 'pg.tls' }, TLS.map((t) => h('option', { value: t, 'data-i18n': `pg.tls.${t}` }))),
  };
  const label = (name) => h('label', { class: `pg-${name}` }, h('span', { 'data-i18n': `pg.${name}` }), fields[name]);

  const editor = window.createEditor();
  const picker = h('input', { type: 'file', accept: '.sql,.txt', hidden: true, onchange: () => load() });
  const open = iconBtn('folder', 'pg.open', () => picker.click(), 'ib');
  const link = h('button', { type: 'submit', 'data-i18n': 'pg.connect' });
  const go = iconBtn('play', 'sqlite.run', () => run(), 'ib primary');
  const stop = iconBtn('stop', 'dialog.cancel', () => api.cancel(job).catch(() => {}), 'ib');
  const note = h('p', { class: 'sqlite-note', role: 'status' });
  const results = h('div', { class: 'pg-results' });
  const code = h('div', { class: 'pg-editor' });
  const form = h('form', { class: 'pg-connection', onsubmit: (e) => { e.preventDefault(); connect(); } },
    Object.keys(fields).map(label), h('div', { class: 'pg-actions' }, link, open, go, stop, picker));
  const tree = h('nav', { class: 'pg-tree', 'data-i18n-aria': 'pg.structure', hidden: true });
  const el = $('#view-pgsql');
  el.append(form, h('div', { class: 'pg-body' }, tree, h('div', { class: 'pg-main' }, code, note, results)));
  editor.mount(code);
  stop.disabled = true;

  // Vor CodeMirror, das Strg/Cmd+Enter selbst belegt.
  code.addEventListener('keydown', (e) => {
    if (e.key === 'Enter' && (e.metaKey || e.ctrlKey) && !e.isComposing) { e.preventDefault(); e.stopPropagation(); run(); }
  }, true);

  const target = () => ({
    host: fields.host.value.trim(), port: Number(fields.port.value), database: fields.database.value.trim(),
    user: fields.user.value.trim(), password: fields.password.value, tls: fields.tls.value,
  });
  // Die angezeigte Struktur gehört zur bisherigen Verbindung.
  form.addEventListener('input', (e) => { if (e.target !== picker) { tables = null; opened.clear(); drawTree(); } });
  form.addEventListener('change', (e) => {
    if (e.target === picker) return;
    const { password, ...rest } = target();
    saved.postgres = rest;
    save();
  });

  async function load() {
    const file = picker.files[0];
    picker.value = ''; // dieselbe Datei lässt sich erneut wählen
    if (!file) return;
    const title = tr('pg.open');
    if (file.size > MAX_FILE) return showError(title, new Error('pg.fileBig'));
    let text;
    // Falsch gelesene Umlaute landeten sonst unbemerkt in der Datenbank.
    try { text = new TextDecoder('utf-8', { fatal: true }).decode(await file.arrayBuffer()); }
    catch { return showError(title, new Error('pg.notUtf8')); }
    editor.load(text);
  }

  const table = (set) => h('table', {},
    h('thead', {}, h('tr', {}, h('th'), set.columns.map((c) => h('th', { scope: 'col' }, c)))),
    h('tbody', {}, set.rows.map((row, i) => h('tr', {}, h('th', { scope: 'row' }, String(i + 1)),
      row.map((v) => h('td', { class: v === null ? 'null' : '', title: v }, v ?? 'NULL'))))));

  function branch(key, open, label, ...kids) {
    const el = h('details', { open: opened.get(key) ?? open }, h('summary', {}, label), ...kids);
    el.addEventListener('toggle', () => opened.set(key, el.open));
    return el;
  }

  const column = (c) => h('li', {}, c.name, ' ', h('span', {}, [c.kind, c.key ? 'PK' : c.not_null && 'NOT NULL'].filter(Boolean).join(' · ')));

  function drawTree() {
    tree.hidden = !tables;
    if (!tables) return tree.replaceChildren();
    const schemas = new Map();
    for (const t of tables) schemas.set(t.schema, [...(schemas.get(t.schema) ?? []), t]);
    const nodes = [...schemas].map(([schema, list]) => branch(JSON.stringify([schema]), true, schema,
      list.map((t) => branch(JSON.stringify([schema, t.name]), false, t.view ? `${t.name} (View)` : t.name, h('ul', {}, t.columns.map(column))))));
    tree.replaceChildren(...(nodes.length ? nodes : [h('p', {}, tr('sqlite.empty'))]));
  }

  function paint() {
    // Beides zugleich: Das Skript lief, aber die Struktur ließ sich danach nicht lesen.
    note.textContent = job ? tr('sqlite.running') : [
      error && tr(error),
      outcome && tr('pg.done', outcome.statements),
      outcome && outcome.statements > outcome.sets.length && tr('pg.more', outcome.sets.length),
    ].filter(Boolean).join(' · ');
    results.replaceChildren(...(outcome?.sets ?? []).map((set, i) => {
      const parts = [
        tr('pg.statement', i + 1),
        set.columns.length ? tr('sqlite.rows', set.affected) : tr('pg.affected', set.affected),
        set.truncated && tr('sqlite.truncated'),
      ].filter(Boolean);
      return h('section', {}, h('h2', {}, parts.join(' · ')), set.columns.length ? h('div', { class: 'xlsx-grid' }, table(set)) : null);
    }));
  }

  // Verbinden und Ausführen teilen sich den Abbrechen-Knopf, deshalb läuft nur eines zur Zeit.
  async function busy(work) {
    if (job || !form.reportValidity()) return;
    job = crypto.randomUUID();
    link.disabled = go.disabled = true; stop.disabled = false;
    // Während des Auftrags bleibt die Verbindung, wie sie ist.
    for (const field of Object.values(fields)) field.disabled = true;
    try {
      await work();
    } finally {
      job = null;
      link.disabled = go.disabled = false; stop.disabled = true;
      for (const field of Object.values(fields)) field.disabled = false;
      drawTree();
      paint();
    }
  }

  async function readStructure(to) {
    try {
      tables = await api.postgres.structure(job, to);
    } catch (e) {
      tables = null;
      error ??= e.message;
    }
  }

  function connect() {
    const to = target(); // vor dem Sperren der Felder lesen
    return busy(async () => {
      outcome = error = null;
      paint();
      await readStructure(to);
    });
  }

  function run() {
    const sql = editor.value;
    if (!sql.trim()) return;
    const to = target();
    return busy(async () => {
      outcome = error = null;
      paint();
      try {
        outcome = await api.postgres.run(job, to, sql);
      } catch (e) {
        error = e.message;
      }
      // Das Skript kann die Struktur geändert haben.
      if (tables) await readStructure(to);
    });
  }

  window.initPgsql = (stored) => {
    fields.host.value = stored?.host ?? 'localhost';
    fields.port.value = stored?.port || 5432;
    fields.database.value = stored?.database ?? '';
    fields.user.value = stored?.user ?? 'postgres';
    fields.tls.value = TLS.includes(stored?.tls) ? stored.tls : 'prefer';
    saved.postgres = stored ?? null;
  };
  document.addEventListener('lang', () => { drawTree(); paint(); });
  translate(el);
})();
