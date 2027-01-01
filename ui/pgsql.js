'use strict';
// PostgreSQL: Verbindung angeben und SQL-Skripte ausführen (Backend: src/postgres.rs).
(() => {
  const api = window.api;
  const MAX_FILE = 5 * 1024 * 1024;
  const TLS = ['disable', 'prefer', 'verify'];
  let job = null;     // Kennung des laufenden Skripts
  let outcome = null; // das angezeigte Ergebnis
  let error = null;   // oder die angezeigte Meldung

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
  const go = iconBtn('play', 'sqlite.run', () => form.requestSubmit(), 'ib primary');
  const stop = iconBtn('stop', 'dialog.cancel', () => api.cancel(job).catch(() => {}), 'ib');
  const note = h('p', { class: 'sqlite-note', role: 'status' });
  const results = h('div', { class: 'pg-results' });
  const code = h('div', { class: 'pg-editor' });
  const form = h('form', { class: 'pg-connection', onsubmit: (e) => { e.preventDefault(); run(); } },
    Object.keys(fields).map(label), h('div', { class: 'pg-actions' }, open, go, stop, picker));
  const el = $('#view-pgsql');
  el.append(form, code, note, results);
  editor.mount(code);
  stop.disabled = true;

  // Vor CodeMirror, das Strg/Cmd+Enter selbst belegt.
  code.addEventListener('keydown', (e) => {
    if (e.key === 'Enter' && (e.metaKey || e.ctrlKey) && !e.isComposing) { e.preventDefault(); e.stopPropagation(); form.requestSubmit(); }
  }, true);

  const target = () => ({
    host: fields.host.value.trim(), port: Number(fields.port.value), database: fields.database.value.trim(),
    user: fields.user.value.trim(), password: fields.password.value, tls: fields.tls.value,
  });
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

  function paint() {
    if (job) note.textContent = tr('sqlite.running');
    else if (error) note.textContent = tr(error);
    else if (outcome) {
      note.textContent = [tr('pg.done', outcome.statements), outcome.statements > outcome.sets.length && tr('pg.more', outcome.sets.length)].filter(Boolean).join(' · ');
    } else note.textContent = '';
    results.replaceChildren(...(outcome?.sets ?? []).map((set, i) => {
      const parts = [
        tr('pg.statement', i + 1),
        set.columns.length ? tr('sqlite.rows', set.affected) : tr('pg.affected', set.affected),
        set.truncated && tr('sqlite.truncated'),
      ].filter(Boolean);
      return h('section', {}, h('h2', {}, parts.join(' · ')), set.columns.length ? h('div', { class: 'xlsx-grid' }, table(set)) : null);
    }));
  }

  async function run() {
    const sql = editor.value;
    if (job || !sql.trim()) return;
    job = crypto.randomUUID();
    outcome = error = null;
    go.disabled = true; stop.disabled = false;
    paint();
    try {
      outcome = await api.postgres.run(job, target(), sql);
    } catch (e) {
      error = e.message;
    } finally {
      job = null;
      go.disabled = false; stop.disabled = true;
      paint();
    }
  }

  window.initPgsql = (stored) => {
    fields.host.value = stored?.host ?? 'localhost';
    fields.port.value = stored?.port || 5432;
    fields.database.value = stored?.database ?? '';
    fields.user.value = stored?.user ?? 'postgres';
    fields.tls.value = TLS.includes(stored?.tls) ? stored.tls : 'prefer';
    saved.postgres = stored ?? null;
  };
  document.addEventListener('lang', paint);
  translate(el);
})();
