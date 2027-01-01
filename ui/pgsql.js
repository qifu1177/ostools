'use strict';
// PostgreSQL: Verbinden, Datenbankstruktur ansehen und SQL-Skripte ausführen (Backend: src/postgres.rs).
// Gelesen wird ohne Rückfrage; vor jeder Änderung an der Datenbank wird gefragt.
(() => {
  const api = window.api;
  const MAX_FILE = 5 * 1024 * 1024;
  const TLS = ['disable', 'prefer', 'verify'];
  const MAX_HISTORY = 20;
  let job = null;     // Kennung des laufenden Skripts
  let outcome = null; // das angezeigte Ergebnis samt SQL und Verbindung
  let message = null; // Meldung zu Skript oder Export, als Funktion wegen des Sprachwechsels
  let error = null;   // oder die angezeigte Meldung
  let tables = null;  // Struktur der verbundenen Datenbank
  let history = [];   // geglückte Verbindungen, die neueste zuerst; value ist das gemerkte Passwort
  const opened = new Map(); // auf- oder zugeklappt, bleibt beim Neuladen erhalten

  const input = (key, props = {}) => h('input', { spellcheck: 'false', autocapitalize: 'off', autocomplete: 'off', 'data-i18n-aria': key, ...props });
  const fields = {
    host: input('pg.host', { required: true }),
    port: input('pg.port', { type: 'number', min: '1', max: '65535', required: true }),
    database: input('pg.database'),
    user: input('pg.user', { required: true }),
    // Wird nur mit „Passwort merken“ gespeichert, dann verschlüsselt (src/secrets.rs).
    password: input('pg.password', { type: 'password' }),
    tls: h('select', { 'data-i18n-aria': 'pg.tls' }, TLS.map((t) => h('option', { value: t, 'data-i18n': `pg.tls.${t}` }))),
  };
  const label = (name) => h('label', { class: `pg-${name}` }, h('span', { 'data-i18n': `pg.${name}` }), fields[name]);

  const remember = h('input', { type: 'checkbox' });
  const recent = iconBtn('history', 'pg.history', () => showHistory(), 'ib');

  const editor = window.createEditor();
  const picker = h('input', { type: 'file', accept: '.sql,.txt', hidden: true, onchange: () => load() });
  const open = iconBtn('folder', 'pg.open', () => picker.click(), 'ib');
  const link = h('button', { type: 'submit', 'data-i18n': 'pg.connect' });
  const go = iconBtn('play', 'sqlite.run', () => run(), 'ib primary');
  const stop = iconBtn('stop', 'dialog.cancel', () => api.cancel(job).catch(() => {}), 'ib');
  const csv = iconBtn('save', 'sqlite.export', () => exportCsv(), 'ib');
  const note = h('p', { class: 'sqlite-note', role: 'status' });
  const results = h('div', { class: 'pg-results' });
  const code = h('div', { class: 'pg-editor' });
  const form = h('form', { class: 'pg-connection', onsubmit: (e) => { e.preventDefault(); connect(); } },
    Object.keys(fields).map(label), h('label', { class: 'pg-remember' }, remember, h('span', { 'data-i18n': 'pg.remember' })),
    h('div', { class: 'pg-actions' }, link, recent, open, go, csv, stop, picker));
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
  form.addEventListener('input', (e) => { if (e.target !== picker && e.target !== remember) { tables = null; opened.clear(); drawTree(); } });
  form.addEventListener('change', (e) => {
    if (e.target === picker) return;
    // Ohne Haken wird das gemerkte Passwort dieser Verbindung sofort vergessen.
    if (e.target === remember && !remember.checked) {
      const key = keyOf(target());
      history = history.map((c) => { if (c.key !== key) return c; const { value, sealed, ...rest } = c; return rest; });
    }
    store();
  });

  const keyOf = (c) => JSON.stringify([c.host, c.port, c.database, c.user]);
  const hasPassword = (c) => Boolean(c.value || c.sealed);

  function store() {
    const { password, ...rest } = target();
    saved.postgres = { ...rest, history };
    save();
  }

  // Nach einer geglückten Verbindung.
  function addToHistory({ password, ...rest }) {
    const key = keyOf(rest);
    const sealed = history.find((c) => c.key === key)?.sealed;
    // sealed: gespeichert, aber gerade nicht entschlüsselbar; bleibt erhalten.
    const secret = !remember.checked ? {} : password ? { value: password } : sealed ? { value: '', sealed } : {};
    history = [{ ...rest, key, ...secret }, ...history.filter((c) => c.key !== key)].slice(0, MAX_HISTORY);
    store();
  }

  function fill(c) {
    for (const name of ['host', 'port', 'database', 'user', 'tls']) fields[name].value = c[name];
    fields.password.value = c.value ?? '';
    remember.checked = hasPassword(c);
  }

  // Mit gemerktem Passwort wird sofort verbunden, sonst wartet das Passwortfeld.
  function start(c) {
    fill(c);
    tables = outcome = error = message = null;
    opened.clear();
    drawTree();
    paint();
    store();
    if (c.value) connect();
    else fields.password.focus();
  }

  function showHistory() {
    const at = recent.getBoundingClientRect();
    const current = keyOf(target());
    const items = history.map((c) => ({
      label: `${c.user}@${c.host}:${c.port}/${c.database || c.user}`, key: hasPassword(c) ? tr('pg.password') : null, run: () => start(c),
    }));
    const forget = () => { history = history.filter((c) => c.key !== current); remember.checked = false; store(); };
    openMenu(at.left, at.bottom + 2, items.length
      ? [...items, '-', { label: tr('pg.forget'), disabled: !history.some((c) => c.key === current), run: forget }]
      : [{ label: tr('pg.noHistory'), disabled: true }]);
  }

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

  function branch(key, open, label, action, ...kids) {
    const el = h('details', { open: opened.get(key) ?? open }, h('summary', {}, label, action), ...kids);
    el.addEventListener('toggle', () => opened.set(key, el.open));
    return el;
  }

  const column = (c) => h('li', {}, c.name, ' ', h('span', {}, [c.kind, c.key ? 'PK' : c.not_null && 'NOT NULL'].filter(Boolean).join(' · ')));

  function drawTree() {
    tree.hidden = !tables;
    if (!tables) return tree.replaceChildren();
    const schemas = new Map();
    for (const t of tables) schemas.set(t.schema, [...(schemas.get(t.schema) ?? []), t]);
    const nodes = [...schemas].map(([schema, list]) => branch(JSON.stringify([schema]), true, schema, null,
      list.map((t) => branch(JSON.stringify([schema, t.name]), false, t.view ? `${t.name} (View)` : t.name, selectButton(t), h('ul', {}, t.columns.map(column))))));
    tree.replaceChildren(...(nodes.length ? nodes : [h('p', {}, tr('sqlite.empty'))]));
  }

  // Bezeichner in Anführungszeichen, damit auch Leerzeichen und Schlüsselwörter gehen.
  const quote = (id) => `"${id.replaceAll('"', '""')}"`;
  const setSql = (insert) => editor.replace({ from: 0, to: editor.length, insert });

  function selectButton(t) {
    return iconBtn('play', 'pg.select', (e) => {
      e.preventDefault(); // nicht zugleich auf- oder zuklappen
      if (job) return;
      setSql(`SELECT * FROM ${quote(t.schema)}.${quote(t.name)} LIMIT 100;`);
      run();
    });
  }

  function status() {
    // Beides zugleich: Das Skript lief, aber die Struktur ließ sich danach nicht lesen.
    note.textContent = job ? tr('sqlite.running') : message ? message() : [
      error && tr(error),
      outcome && tr('pg.done', outcome.statements),
      outcome && outcome.statements > outcome.sets.length && tr('pg.more', outcome.sets.length),
    ].filter(Boolean).join(' · ');
  }

  // Ein Ergebnis mit Zeilen bekommt Markieren, Kopieren und die Skripte.
  function section(set, index) {
    const title = h('h2', {}, [
      tr('pg.statement', index + 1),
      set.columns.length ? tr('sqlite.rows', set.affected) : tr('pg.affected', set.affected),
      set.truncated && tr('sqlite.truncated'),
    ].filter(Boolean).join(' · '));
    if (!set.columns.length) return h('section', {}, h('header', {}, title));
    const grid = h('div', { class: 'xlsx-grid', tabindex: '0' }, h('table', {},
      h('thead', {}, h('tr', {}, h('th'), set.columns.map((c) => h('th', { scope: 'col' }, c)))),
      h('tbody', {}, set.rows.map((row, i) => h('tr', {}, h('th', { scope: 'row' }, String(i + 1)),
        row.map((v) => h('td', { class: v === null ? 'null' : '', title: v }, window.cellText(v))))))));
    // Skripte lesen das Ergebnis erneut; das geht nicht, wenn das SQL etwas ändert.
    const unusable = !set.rows.length || outcome.wrote;
    const scripts = () => ['insert', 'update', 'delete'].map((kind) => (
      { label: tr(`sqlite.script.${kind}`), disabled: unusable || Boolean(job), run: () => script(index, kind, sel.area()) }));
    const sel = window.bindGrid(grid, () => set, scripts);
    const take = iconBtn('copy', 'sqlite.copy', () => sel.copy(true), 'ib');
    const make = iconBtn('lines', 'sqlite.script', () => {
      const at = make.getBoundingClientRect();
      openMenu(at.left, at.bottom + 2, scripts());
    }, 'ib');
    make.disabled = unusable;
    return h('section', {}, h('header', {}, title, take, make), grid);
  }

  function paint() {
    results.replaceChildren(...(outcome?.sets ?? []).map(section));
    status();
  }

  // Alle Aufträge teilen sich den Abbrechen-Knopf, deshalb läuft nur einer zur Zeit.
  // Ohne repaint bleibt das Ergebnis samt Auswahl stehen.
  async function busy(work, repaint = true) {
    if (job || !form.reportValidity()) return;
    job = crypto.randomUUID();
    message = null;
    link.disabled = go.disabled = csv.disabled = recent.disabled = remember.disabled = true; stop.disabled = false;
    // Während des Auftrags bleibt die Verbindung, wie sie ist.
    for (const field of Object.values(fields)) field.disabled = true;
    status();
    try {
      await work();
    } finally {
      job = null;
      link.disabled = go.disabled = csv.disabled = recent.disabled = remember.disabled = false; stop.disabled = true;
      for (const field of Object.values(fields)) field.disabled = false;
      drawTree();
      if (repaint) paint(); else status();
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
      results.replaceChildren();
      await readStructure(to);
      if (tables) addToHistory(to);
    });
  }

  function run() {
    const sql = editor.value;
    if (!sql.trim()) return;
    const to = target();
    return busy(async () => {
      outcome = error = null;
      results.replaceChildren();
      let write = false;
      try {
        let answer;
        try {
          answer = await api.postgres.run(job, to, sql, false);
        } catch (e) {
          if (e.message !== 'err.pg_readonly') throw e;
          const ok = await ask({ title: tr('sqlite.writeTitle', to.database || to.user), body: tr('sqlite.writeBody'), buttons: [{ label: tr('sqlite.run'), value: 'ok', kind: 'danger' }] });
          if (ok !== 'ok') throw e;
          write = true;
          answer = await api.postgres.run(job, to, sql, true);
        }
        outcome = { ...answer, sql, to };
        addToHistory(to);
      } catch (e) {
        error = e.message;
      }
      // Das Skript kann die Struktur geändert haben.
      if (write && tables) await readStructure(to);
    });
  }

  // Schreibt das Skript für die markierten Zeilen (ohne Markierung: alle) in den Editor, ohne es auszuführen.
  function script(index, kind, area) {
    const { sql, to, sets } = outcome;
    const a = area ?? { top: 0, bottom: sets[index].rows.length - 1 };
    const rows = sets[index].rows.slice(a.top, a.bottom + 1);
    return busy(async () => {
      try {
        setSql(await api.postgres.script(job, to, sql, index, kind, a.top, rows));
        message = () => tr('sqlite.scripted', rows.length);
      } catch (e) {
        const { message: text } = e;
        message = () => tr(text);
      }
    }, false);
  }

  // Führt das SQL erneut aus (nur lesend) und speichert das ganze Ergebnis im Download-Ordner.
  function exportCsv() {
    const sql = editor.value;
    if (!sql.trim()) return;
    const to = target();
    return busy(async () => {
      try {
        const done = await api.postgres.export(job, to, sql);
        message = () => tr('pg.exported', done.name, done.rows);
      } catch (e) {
        const { message: text } = e;
        message = () => tr(text);
      }
    }, false);
  }

  window.initPgsql = (stored) => {
    fields.host.value = stored?.host ?? 'localhost';
    fields.port.value = stored?.port || 5432;
    fields.database.value = stored?.database ?? '';
    fields.user.value = stored?.user ?? 'postgres';
    fields.tls.value = TLS.includes(stored?.tls) ? stored.tls : 'prefer';
    saved.postgres = stored ?? null;
    history = stored?.history ?? [];
    // Das gemerkte Passwort der zuletzt angegebenen Verbindung steht gleich im Feld.
    const last = history.find((c) => c.key === keyOf(target()));
    if (last) { fields.password.value = last.value ?? ''; remember.checked = hasPassword(last); }
  };
  document.addEventListener('lang', () => { drawTree(); paint(); });
  translate(el);
})();
