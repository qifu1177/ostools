'use strict';
// API-Test: Anfragen bearbeiten, senden und aus Swagger/OpenAPI übernehmen.
(() => {
  const api = window.api;
  const METHODS = ['GET', 'POST', 'PUT', 'PATCH', 'DELETE', 'HEAD', 'OPTIONS'];
  const el = $('#view-api');
  const responses = new Map(); // je Anfrage: { busy } | { error } | Antwort; wird nicht gespeichert
  let state = { items: [], current: null };
  let tab = 'params';

  const current = () => state.items.find((x) => x.id === state.current);
  const persist = () => { saved.api = state; save(); };
  const blank = () => ({ id: crypto.randomUUID(), collection: '', group: '', name: '', method: 'GET', url: '', params: [], headers: [], body: '' });
  const label = (x) => x.name || x.url || tr('api.untitled');

  const search = h('input', { type: 'search', oninput: () => renderList() });
  const list = h('div', { class: 'api-list' });
  const newButton = iconBtn('newFile', 'api.new', () => add(blank()), 'ib');
  const importButton = iconBtn('down', 'api.import', () => importSpec(), 'ib');
  const main = h('section', { class: 'api-main' });
  const output = h('div', { class: 'api-response' });
  el.append(h('aside', { class: 'api-side' }, h('div', { class: 'api-bar' }, search, newButton, importButton), list), main);

  function add(item) {
    state.items.push(item);
    select(item.id);
  }
  function select(id) {
    state.current = id;
    persist(); renderList(); renderEditor();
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
    for (const collection of new Set(shown.map((x) => x.collection))) {
      const mine = shown.filter((x) => x.collection === collection);
      const title = collection || tr('api.own');
      kids.push(h('div', { class: 'api-collection' }, h('strong', {}, title),
        iconBtn('trash', 'api.deleteCollection', () => remove(state.items.filter((x) => x.collection === collection), tr('api.deleteCollectionAsk', title)))));
      for (const group of new Set(mine.map((x) => x.group))) {
        if (group) kids.push(h('div', { class: 'api-group' }, group));
        kids.push(...mine.filter((x) => x.group === group).map((x) => h('button', {
          type: 'button', class: 'api-item', 'aria-current': x.id === state.current && 'true', title: `${x.method} ${x.url}`, onclick: () => select(x.id),
        }, h('span', { class: `api-method ${x.method}` }, x.method), h('span', {}, label(x)))));
      }
    }
    if (!kids.length) kids.push(h('p', { class: 'empty' }, tr(state.items.length ? 'api.noMatch' : 'api.empty')));
    list.replaceChildren(...kids);
  }

  function field(item, key, props) {
    const input = h('input', { spellcheck: 'false', ...props, oninput: (e) => { item[key] = e.target.value; persist(); if (key !== 'value') renderList(); } });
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
    const input = h('input', {
      spellcheck: 'false', placeholder: tr(hint), 'aria-label': tr(hint),
      oninput: (e) => { row[key] = e.target.value; row.on = true; e.target.parentElement.firstChild.checked = true; persist(); },
    });
    input.value = row[key];
    return input;
  }

  function renderEditor() {
    const item = current();
    if (!item) { main.replaceChildren(h('p', { class: 'empty' }, tr('api.intro'))); return; }
    const method = h('select', { 'aria-label': tr('api.method'), onchange: (e) => { item.method = e.target.value; persist(); renderList(); } },
      METHODS.map((m) => h('option', { value: m, selected: m === item.method }, m)));
    let area = null;
    if (tab === 'body') {
      area = h('textarea', { spellcheck: 'false', 'aria-label': tr('api.body'), oninput: (e) => { item.body = e.target.value; persist(); } });
      area.value = item.body;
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
      h('div', { class: 'api-editor' }, area ?? pairs(item[tab])),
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
    let url = item.url.trim();
    const open = url.match(/\{[^{}/]*\}/);
    if (open) { toast(tr('api.fillPath', open[0])); return; }
    const query = item.params.filter((p) => p.on && p.key).map((p) => `${encodeURIComponent(p.key)}=${encodeURIComponent(p.value)}`).join('&');
    if (query) url += (url.includes('?') ? '&' : '?') + query;
    const req = { method: item.method, url, body: item.body, headers: item.headers.filter((p) => p.on && p.key.trim()).map((p) => [p.key, p.value]) };
    responses.set(item.id, { busy: true });
    renderResponse();
    try { responses.set(item.id, await api.http.send(req)); } catch (e) { responses.set(item.id, { error: e.message }); }
    if (state.current === item.id) renderResponse();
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
    search.value = '';
    select(items[0].id);
    toast(tr('api.imported', items.length));
  }

  function render() {
    search.placeholder = tr('api.search'); search.setAttribute('aria-label', tr('api.search'));
    setIcon(newButton, 'newFile', 'api.new'); setIcon(importButton, 'down', 'api.import');
    renderList(); renderEditor();
  }

  window.initApi = (stored) => {
    if (Array.isArray(stored?.items)) state = { items: stored.items, current: stored.current };
    saved.api = state;
    render();
  };
  document.addEventListener('lang', render);
})();
