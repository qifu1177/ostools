'use strict';
// API-Test: Anfragen bearbeiten, senden und aus Swagger/OpenAPI übernehmen.
(() => {
  const api = window.api;
  const METHODS = ['GET', 'POST', 'PUT', 'PATCH', 'DELETE', 'HEAD', 'OPTIONS'];
  const el = $('#view-api');
  const responses = new Map(); // je Anfrage: { busy } | { error } | Antwort; wird nicht gespeichert
  // Jede Umgebung gehört zu einer Sammlung (collection; null = für alle), chosen merkt sich je Sammlung die gewählte,
  // damit ein Token nicht an die falsche API geht.
  let state = { items: [], current: null, envs: [], chosen: {}, closed: [] };
  const files = new WeakMap(); // je Formularzeile die gewählten Dateien; nach einem Neustart neu zu wählen
  const MAX_UPLOAD = 20 * 1024 * 1024;
  let tab = 'params';
  let editing = false; // statt der Anfrage die Variablen zeigen

  const current = () => state.items.find((x) => x.id === state.current);
  const persist = () => { saved.api = state; save(); };
  const blank = () => ({ id: crypto.randomUUID(), collection: '', group: '', name: '', method: 'GET', url: '', params: [], headers: [], body: '', multipart: false, form: [] });
  const label = (x) => x.name || x.url || tr('api.untitled');
  const collectionOf = () => current()?.collection ?? '';
  const envsOf = (collection) => state.envs.filter((e) => e.collection == null || e.collection === collection);
  const currentEnv = () => envsOf(collectionOf()).find((e) => e.id === state.chosen[collectionOf()]);

  const search = h('input', { type: 'search', oninput: () => renderList() });
  const list = h('div', { class: 'api-list' });
  const newButton = iconBtn('newFile', 'api.new', () => add(blank()), 'ib');
  const importButton = iconBtn('down', 'api.import', () => importSpec(), 'ib');
  const main = h('section', { class: 'api-main' });
  const output = h('div', { class: 'api-response' });
  // Breite des linken Bereichs; wird mit dem Zustand gespeichert, Doppelklick stellt den Standard wieder her.
  const grip = h('div', { class: 'api-grip' });
  const applySide = () => { if (state.side) el.style.setProperty('--api-side', `${state.side}px`); else el.style.removeProperty('--api-side'); };
  grip.addEventListener('pointerdown', (e) => { if (e.button === 0) grip.setPointerCapture(e.pointerId); });
  grip.addEventListener('pointermove', (e) => {
    if (!grip.hasPointerCapture(e.pointerId)) return;
    const all = el.getBoundingClientRect();
    state.side = Math.round(Math.max(180, Math.min(all.width * 0.6, e.clientX - all.left)));
    applySide();
  });
  grip.addEventListener('lostpointercapture', () => persist());
  grip.addEventListener('dblclick', () => { delete state.side; applySide(); persist(); });
  el.append(h('aside', { class: 'api-side' }, h('div', { class: 'api-bar' }, search, newButton, importButton),
    list), grip, main);

  // Zugeklappte Ordner des Baums merkt sich state.closed.
  const nodeKey = (...path) => JSON.stringify(path);
  function reveal(item) {
    state.closed = state.closed.filter((k) => k !== nodeKey(item.collection) && k !== nodeKey(item.collection, item.group));
  }
  function toggle(key) {
    if (search.value.trim()) return; // die Suche zeigt alles offen, damit kein Treffer verborgen bleibt
    state.closed = state.closed.includes(key) ? state.closed.filter((k) => k !== key) : [...state.closed, key];
    persist(); renderList();
    $$('.api-folder', list).find((b) => b.dataset.key === key)?.focus();
  }
  function folder(key, name, open) {
    return h('button', { type: 'button', class: 'api-folder', 'data-key': key, 'aria-expanded': String(open), title: name, onclick: () => toggle(key) },
      svg(ICONS.fwd), h('span', {}, name));
  }

  function add(item) {
    state.items.push(item);
    reveal(item);
    select(item.id);
  }
  function select(id) {
    state.current = id;
    editing = false;
    persist(); renderList(); renderEditor();
  }
  function addEnv(name, collection) {
    const env = { id: crypto.randomUUID(), name, collection, vars: [] };
    state.envs.push(env);
    return env;
  }
  // Der Editor zeigt die Umgebung der angeklickten Anfrage, deshalb wechselt er bei Bedarf zur API der Zeile.
  function focusCollection(collection) {
    if (collectionOf() === collection) return;
    state.current = state.items.find((x) => x.collection === collection).id;
    editing = false;
  }
  function newEnv(collection) {
    focusCollection(collection);
    const env = addEnv(tr('api.env'), collection);
    env.vars = [{ key: 'baseUrl', value: '' }, { key: 'token', value: '' }];
    state.chosen[collection] = env.id;
    editing = true;
    persist(); renderList(); renderEditor();
  }
  function editEnv(collection) {
    focusCollection(collection);
    editing = !editing;
    persist(); renderList(); renderEditor();
  }
  async function removeEnv(env) {
    if (await ask({ title: tr('api.deleteEnvAsk', env.name), buttons: [{ label: tr('files.delete'), value: 'ok', kind: 'danger' }] }) !== 'ok') return;
    state.envs = state.envs.filter((e) => e !== env);
    editing = false;
    persist(); renderList(); renderEditor();
  }
  // Die Ansicht folgt der Umgebung zur neuen API, sonst verschwände sie beim Umhängen aus dem Editor.
  function assignEnv(env, collection) {
    env.collection = collection;
    if (collection != null) {
      for (const c of Object.keys(state.chosen)) if (c !== collection && state.chosen[c] === env.id) delete state.chosen[c];
      if (collectionOf() !== collection) {
        const item = state.items.find((x) => x.collection === collection);
        state.current = item.id;
        reveal(item);
      }
    }
    state.chosen[collectionOf()] = env.id;
    persist(); renderList(); renderEditor();
    $('.api-scope select', main)?.focus();
  }
  function scopePicker(env) {
    const scopes = [null, ...new Set([...state.items.map((x) => x.collection), ...(env.collection == null ? [] : [env.collection])])];
    return h('label', { class: 'api-bar api-scope' }, tr('api.envScope'),
      h('select', { onchange: (e) => assignEnv(env, scopes[e.target.value]) },
        scopes.map((c, i) => h('option', { value: i, selected: c === (env.collection ?? null) }, c === null ? tr('api.envAll') : c || tr('api.own')))));
  }
  // Die Zeile unter jeder API, mit der man ihre Umgebung wählt, bearbeitet und anlegt.
  function envBar(collection) {
    const envs = envsOf(collection);
    const env = envs.find((e) => e.id === state.chosen[collection]);
    const picker = h('select', { 'aria-label': tr('api.env'), onchange: (e) => {
      state.chosen[collection] = e.target.value;
      persist(); renderList(); renderEditor();
      $$('.api-env', list).find((bar) => bar.dataset.collection === collection)?.firstChild.focus();
    } }, h('option', { value: '' }, tr('api.noEnv')),
    envs.map((e) => h('option', { value: e.id, selected: e === env }, e.name || tr('api.untitled'))));
    const edit = iconBtn('rename', 'api.editEnv', () => editEnv(collection), 'ib');
    edit.disabled = !env;
    return h('div', { class: 'api-bar api-env', 'data-collection': collection }, picker, edit,
      iconBtn('plus', 'api.newEnv', () => newEnv(collection), 'ib'));
  }
  async function remove(items, title) {
    if (await ask({ title, buttons: [{ label: tr('files.delete'), value: 'ok', kind: 'danger' }] }) !== 'ok') return;
    state.items = state.items.filter((x) => !items.includes(x));
    items.forEach((x) => responses.delete(x.id));
    select(current() ? state.current : state.items[0]?.id ?? null);
  }

  function renderList() {
    const q = search.value.trim().toLowerCase();
    const shown = state.items.filter((x) => !q || [x.name, x.url, x.method, x.group, x.collection].some((s) => s.toLowerCase().includes(q)));
    const kids = [];
    const isOpen = (key) => Boolean(q) || !state.closed.includes(key);
    const entry = (x) => h('button', {
      type: 'button', class: 'api-item', 'aria-current': x.id === state.current && 'true', title: `${x.method} ${x.url}`, onclick: () => select(x.id),
    }, h('span', { class: `api-method ${x.method}` }, x.method), h('span', {}, label(x)));
    for (const collection of new Set(shown.map((x) => x.collection))) {
      const mine = shown.filter((x) => x.collection === collection);
      const title = collection || tr('api.own');
      const key = nodeKey(collection);
      kids.push(h('div', { class: 'api-collection' }, folder(key, title, isOpen(key)),
        iconBtn('trash', 'api.deleteCollection', () => remove(state.items.filter((x) => x.collection === collection), tr('api.deleteCollectionAsk', title)))));
      if (!isOpen(key)) continue;
      const branch = [envBar(collection)];
      for (const group of new Set(mine.map((x) => x.group))) {
        const entries = mine.filter((x) => x.group === group);
        if (!group) { branch.push(...entries.map(entry)); continue; }
        const sub = nodeKey(collection, group);
        branch.push(folder(sub, group, isOpen(sub)));
        if (isOpen(sub)) branch.push(h('div', { class: 'api-branch' }, entries.map(entry)));
      }
      kids.push(h('div', { class: 'api-branch' }, branch));
    }
    if (!kids.length) kids.push(h('p', { class: 'empty' }, tr(state.items.length ? 'api.noMatch' : 'api.empty')));
    list.replaceChildren(...kids);
  }

  function field(item, key, props) {
    const input = h('input', { spellcheck: 'false', oninput: (e) => { item[key] = e.target.value; if (key === 'value') delete item.sealed; persist(); if (key !== 'value') renderList(); }, ...props });
    input.value = item[key];
    return input;
  }

  function pairs(rows) {
    return [
      ...rows.map((row, i) => h('div', { class: 'api-pair' },
        h('input', { type: 'checkbox', checked: row.on, 'aria-label': tr('api.use'), onchange: (e) => { row.on = e.target.checked; persist(); } }),
        pairField(row, 'key', 'api.key'), pairField(row, 'value', 'api.value'),
        iconBtn('close', 'api.removeRow', () => { rows.splice(i, 1); persist(); renderEditor(); }, 'ib'))),
      h('button', { type: 'button', onclick: () => { rows.push({ on: true, key: '', value: '' }); persist(); renderEditor(); } }, tr('api.addRow')),
    ];
  }
  // Wer etwas einträgt, will die Zeile auch senden.
  function pairField(row, key, hint) {
    const shown = key === 'value' && row.sealed && !row.value ? 'api.locked' : hint;
    const input = h('input', {
      spellcheck: 'false', placeholder: tr(shown), 'aria-label': tr(shown),
      oninput: (e) => { row[key] = e.target.value; if (key === 'value') delete row.sealed; row.on = true; e.target.parentElement.firstChild.checked = true; persist(); },
    });
    input.value = row[key];
    return input;
  }

  function formRows(rows) {
    return [
      ...rows.map((row, i) => h('div', { class: 'api-pair api-form' },
        h('input', { type: 'checkbox', checked: row.on, 'aria-label': tr('api.use'), onchange: (e) => { row.on = e.target.checked; persist(); } }),
        pairField(row, 'key', 'api.key'),
        h('select', { 'aria-label': tr('api.type'), onchange: (e) => { row.file = e.target.value === 'file'; row.value = ''; delete row.sealed; files.delete(row); persist(); renderEditor(); } },
          [['text', 'api.text'], ['file', 'api.file']].map(([value, key]) => h('option', { value, selected: (value === 'file') === Boolean(row.file) }, tr(key)))),
        row.file ? filePicker(row) : pairField(row, 'value', 'api.value'),
        iconBtn('close', 'api.removeRow', () => { rows.splice(i, 1); persist(); renderEditor(); }, 'ib'))),
      h('button', { type: 'button', onclick: () => { rows.push({ on: true, key: '', value: '', file: false }); persist(); renderEditor(); } }, tr('api.addRow')),
    ];
  }
  function filePicker(row) {
    const picker = h('input', { type: 'file', multiple: true, hidden: true, onchange: (e) => {
      const chosen = [...e.target.files];
      if (!chosen.length) return;
      files.set(row, chosen);
      row.value = chosen.map((f) => f.name).join(', ');
      row.on = true;
      persist(); renderEditor();
    } });
    const text = !row.value ? tr('api.chooseFile') : files.has(row) ? row.value : tr('api.chooseAgain', row.value);
    return h('span', { class: 'api-file' }, h('button', { type: 'button', title: text, onclick: () => picker.click() }, text), picker);
  }

  function renderVariables(env) {
    const named = (obj, key, hint) => field(obj, key, { placeholder: tr(hint), 'aria-label': tr(hint), ...(obj === env && { class: 'api-name', oninput: (e) => { env.name = e.target.value; persist(); renderList(); } }) });
    main.replaceChildren(
      h('div', { class: 'api-bar' }, named(env, 'name', 'api.envName'), iconBtn('trash', 'api.deleteEnv', () => removeEnv(env), 'ib')),
      scopePicker(env),
      h('p', { class: 'api-hint' }, tr('api.envHint')),
      h('div', { class: 'api-editor api-vars' },
        ...env.vars.map((row, i) => h('div', { class: 'api-pair api-var' }, named(row, 'key', 'api.key'), named(row, 'value', row.sealed && !row.value ? 'api.locked' : 'api.value'),
          iconBtn('close', 'api.removeRow', () => { env.vars.splice(i, 1); persist(); renderEditor(); }, 'ib'))),
        h('button', { type: 'button', onclick: () => { env.vars.push({ key: '', value: '' }); persist(); renderEditor(); } }, tr('api.addRow'))));
  }

  function renderEditor() {
    const env = currentEnv();
    if (editing && env) { renderVariables(env); return; }
    const item = current();
    if (!item) { main.replaceChildren(h('p', { class: 'empty' }, tr('api.intro'))); return; }
    const method = h('select', { 'aria-label': tr('api.method'), onchange: (e) => { item.method = e.target.value; persist(); renderList(); } },
      METHODS.map((m) => h('option', { value: m, selected: m === item.method }, m)));
    let content;
    if (tab !== 'body') content = pairs(item[tab]);
    else {
      const kind = h('select', { class: 'api-kind', 'aria-label': tr('api.bodyKind'), onchange: (e) => { item.multipart = e.target.value === 'form'; persist(); renderEditor(); } },
        [['text', 'api.text'], ['form', 'api.form']].map(([value, key]) => h('option', { value, selected: (value === 'form') === Boolean(item.multipart) }, tr(key))));
      if (item.multipart) content = [kind, ...formRows(item.form ??= [])];
      else {
        const area = h('textarea', { spellcheck: 'false', 'aria-label': tr('api.body'), oninput: (e) => { item.body = e.target.value; persist(); } });
        area.value = item.body;
        content = [kind, area];
      }
    }
    main.replaceChildren(
      h('div', { class: 'api-bar' },
        field(item, 'name', { class: 'api-name', placeholder: tr('api.name'), 'aria-label': tr('api.name') }),
        iconBtn('trash', 'api.delete', () => remove([item], tr('api.deleteAsk', label(item))), 'ib')),
      h('form', { class: 'api-bar', onsubmit: (e) => { e.preventDefault(); send(item); } },
        method, field(item, 'url', { class: 'api-url', placeholder: 'https://', 'aria-label': 'URL' }),
        h('button', { class: 'primary api-send' }, tr('api.send'))),
      h('div', { class: 'api-bar segment' }, [['params', 'api.params'], ['headers', 'api.headers'], ['body', 'api.body']].map(([id, key]) => h('button', {
        type: 'button', 'aria-pressed': String(tab === id), onclick: () => { tab = id; renderEditor(); },
      }, tr(key)))),
      h('div', { class: 'api-editor' }, content),
      output);
    renderResponse();
  }

  // Eingerückt nur, wenn dabei keine langen Zahlen gerundet werden.
  function pretty(text) {
    if (/\d{16}/.test(text)) return text;
    try { return JSON.stringify(JSON.parse(text), null, 2); } catch { return text; }
  }

  function renderResponse() {
    const res = responses.get(state.current);
    const button = $('.api-send', main);
    if (button) button.disabled = Boolean(res?.busy);
    if (!res) { output.replaceChildren(); return; }
    if (res.busy || res.error) {
      output.replaceChildren(h('p', { class: res.error ? 'api-error' : 'empty' }, res.busy ? tr('api.sending') : tr(res.error)));
      return;
    }
    const size = res.size < 1024 ? `${res.size} B` : `${(res.size / 1024).toLocaleString(locale(), { maximumFractionDigits: 1 })} KB`;
    const body = res.binary ? tr('api.binary') : pretty(res.body);
    output.replaceChildren(
      h('div', { class: 'api-bar' },
        h('strong', { class: res.status < 400 ? 'api-ok' : 'api-error' }, `${res.status} ${res.reason}`),
        h('span', {}, `${res.ms} ms`), h('span', {}, size), res.truncated ? h('span', {}, tr('api.truncated')) : null,
        h('button', { type: 'button', class: 'api-copy', disabled: res.binary, onclick: () => api.copyText(res.body).then(() => toast(tr('api.copied'))) }, tr('api.copy'))),
      h('details', {}, h('summary', {}, `${tr('api.headers')} (${res.headers.length})`), h('pre', {}, res.headers.map(([k, v]) => `${k}: ${v}`).join('\n'))),
      h('pre', { class: 'api-body' }, body));
  }

  async function send(item) {
    if (responses.get(item.id)?.busy) return;
    const vars = new Map((currentEnv()?.vars ?? []).map((v) => [v.key.trim(), v.value]));
    let missing = null;
    const fill = (text) => text.replace(/\{\{\s*([^{}]+?)\s*\}\}/g, (all, name) => {
      if (vars.get(name)) return vars.get(name);
      missing ??= name;
      return all;
    });
    let url = fill(item.url.trim());
    const query = item.params.filter((p) => p.on && p.key).map((p) => `${encodeURIComponent(fill(p.key))}=${encodeURIComponent(fill(p.value))}`).join('&');
    const headers = item.headers.filter((p) => p.on && p.key.trim()).map((p) => [fill(p.key), fill(p.value)]);
    const body = item.multipart ? '' : fill(item.body);
    const parts = [];
    let unchosen = null;
    let uploadSize = 0;
    for (const row of item.multipart ? item.form ?? [] : []) {
      if (!row.on || !row.key.trim()) continue;
      const key = fill(row.key);
      if (!row.file) parts.push([key, fill(row.value)]);
      else if (!files.has(row)) unchosen ??= key;
      else for (const f of files.get(row)) { parts.push([key, f]); uploadSize += f.size; }
    }
    if (missing) { toast(tr('api.noValue', missing)); return; }
    const locked = [...item.params, ...item.headers, ...(item.multipart ? item.form ?? [] : [])].find((p) => p.on && p.sealed && !p.value);
    if (locked) { toast(`${locked.key}: ${tr('api.locked')}`); return; }
    const open = url.match(/\{[^{}/]*\}/);
    if (open) { toast(tr('api.fillPath', open[0])); return; }
    if (unchosen) { toast(tr('api.noFile', unchosen)); return; }
    if (uploadSize > MAX_UPLOAD) { toast(tr('api.filesBig')); return; }
    if (query) url += (url.includes('?') ? '&' : '?') + query;
    const req = { method: item.method, url, body, headers };
    responses.set(item.id, { busy: true });
    renderResponse();
    try {
      if (item.multipart) await attach(req, parts);
      responses.set(item.id, await api.http.send(req));
    } catch (e) { responses.set(item.id, { error: e.message }); }
    if (state.current === item.id) renderResponse();
  }

  // Der Webview baut das multipart/form-data samt Grenze selbst.
  async function attach(req, parts) {
    const form = new FormData();
    for (const [key, value] of parts) form.append(key, value);
    const packed = new Response(form);
    req.raw = Array.from(new Uint8Array(await packed.arrayBuffer()));
    req.headers = req.headers.filter(([k]) => k.trim().toLowerCase() !== 'content-type');
    req.headers.push(['Content-Type', packed.headers.get('content-type')]);
  }

  async function importSpec() {
    let content = '';
    const file = h('input', {
      type: 'file', accept: '.json,.yaml,.yml', 'aria-label': tr('api.importFile'),
      onchange: async (e) => { content = (await e.target.files[0]?.text()) ?? ''; },
    });
    const url = await ask({ title: tr('api.import'), body: [tr('api.importHint'), file], input: '', buttons: [{ label: tr('api.importGo'), value: 'ok', kind: 'primary' }] });
    const source = url?.trim() || (url === '' ? content : '');
    if (!source) return;
    toast(tr('api.importing'));
    let spec;
    try { spec = await api.http.import(source); } catch (e) { $('#toast').hidden = true; await showError(tr('api.importFailed'), e); return; }
    $('#toast').hidden = true;
    const collection = spec.title || 'API';
    const old = state.items.filter((x) => x.collection === collection);
    if (old.length && await ask({ title: tr('api.replaceAsk', collection), body: tr('api.replaceBody'), buttons: [{ label: tr('files.replace'), value: 'ok', kind: 'danger' }] }) !== 'ok') return;
    const items = spec.operations.map((op) => ({ ...op, id: crypto.randomUUID(), collection }));
    state.items = state.items.filter((x) => x.collection !== collection).concat(items);
    // Eingetragene Werte wie das Token bleiben beim erneuten Import erhalten. Nur baseUrl folgt einem neuen Link,
    // aber bloß in der Umgebung der Sammlung: andere wie „Staging“ hat man selbst eingerichtet.
    const envs = envsOf(collection);
    const env = envs.find((e) => e.id === state.chosen[collection]) ?? envs.find((e) => e.name === collection) ?? addEnv(collection, collection);
    for (const [key, value] of spec.variables) {
      const row = env.vars.find((v) => v.key === key);
      if (!row) env.vars.push({ key, value });
      else if (!row.value || (key === 'baseUrl' && env.name === collection && /^https?:/i.test(source))) { row.value = value; delete row.sealed; }
    }
    state.chosen[collection] = env.id;
    search.value = '';
    reveal(items[0]);
    select(items[0].id);
    toast(tr('api.imported', items.length));
  }

  function render() {
    search.placeholder = tr('api.search'); search.setAttribute('aria-label', tr('api.search'));
    setIcon(newButton, 'newFile', 'api.new'); setIcon(importButton, 'down', 'api.import');
    renderList(); renderEditor();
  }

  // Ältere Stände kennen keine Zuordnung. Passt eine Umgebung zu genau einer Sammlung, gehört sie ihr;
  // sonst bleibt sie für alle sichtbar, damit keine verschwindet.
  function assignEnvs() {
    for (const env of state.envs) {
      if (env.collection !== undefined) continue;
      const users = Object.keys(state.chosen).filter((c) => state.chosen[c] === env.id);
      const named = !users.length && state.items.some((x) => x.collection === env.name);
      env.collection = users.length === 1 ? users[0] : named ? env.name : null;
    }
  }

  window.initApi = (stored) => {
    if (Array.isArray(stored?.items)) state = { items: stored.items, current: stored.current, envs: stored.envs ?? [], chosen: stored.chosen ?? {}, closed: stored.closed ?? [], side: stored.side };
    assignEnvs();
    saved.api = state;
    applySide();
    render();
  };
  document.addEventListener('lang', render);
})();
