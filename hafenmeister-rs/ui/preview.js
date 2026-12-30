'use strict';
// Vorschau anstelle des rechten Fensters: Bild, Video, PDF, Markdown und Text (Markdown und Text bearbeitbar).
(() => {
  const api = window.api;
  const KINDS = {
    image: ['png', 'jpg', 'jpeg', 'gif', 'webp', 'bmp', 'svg', 'ico', 'avif'],
    video: ['mp4', 'm4v', 'mov', 'webm', 'ogv'],
    pdf: ['pdf'],
    markdown: ['md', 'markdown', 'mdown', 'mkd'],
  };
  // Alles Übrige wird als Text versucht; das Backend weist Binärdateien ab.
  const kindOf = (name) => {
    const ext = name.slice(name.lastIndexOf('.') + 1).toLowerCase();
    return Object.keys(KINDS).find((k) => KINDS[k].includes(ext)) ?? 'text';
  };

  let isOpen = false;
  let file = null;      // gezeigter Eintrag
  let latest = null;    // zuletzt ausgewählter Eintrag
  let doc = null;       // { text, crlf, mtime }, nur bei Text und Markdown
  let editing = false;  // Markdown: Quelltext statt Ansicht
  let saving = false;
  let token = 0;

  const el = $('#preview');
  const button = (icon, key, run, cls = '') => iconBtn(icon, key, run, `ib ${cls}`);
  const ui = {
    name: h('strong'),
    mode: button('rename', 'preview.edit', () => { editing = !editing; render(); }),
    discard: button('discard', 'preview.discard', () => discard()),
    save: button('save', 'preview.save', () => save().then(() => update(latest)), 'primary'),
    hint: h('p', { class: 'note', role: 'status' }),
    body: h('div', { class: 'preview-body' }),
    area: h('textarea', { spellcheck: 'false', 'data-i18n-aria': 'preview.editor', oninput: () => status() }),
  };
  const find = createFind(ui.body, ui.area);
  let full = false;     // Vorschau füllt das ganze Fenster
  ui.full = button('expand', 'preview.full', () => setFull(!full));
  const head = h('div', { class: 'preview-head' }, ui.name, find.button, ui.mode, ui.discard, ui.save, ui.full);
  el.replaceChildren(head, find.bar, ui.hint, ui.body);
  translate(el);

  const dirty = () => doc !== null && ui.area.value !== doc.text;
  const say = (node, key) => { node.dataset.i18n = key; node.textContent = key ? tr(key) : ''; };
  const message = (key) => { const p = h('p', { class: 'empty' }); say(p, key); ui.body.replaceChildren(p); find.refresh(); };

  function status() {
    const changed = dirty();
    ui.name.textContent = file?.name ?? tr('preview.title');
    ui.name.title = file?.path ?? '';
    ui.mode.hidden = !doc || kindOf(file.name) !== 'markdown';
    setIcon(ui.mode, editing ? 'eye' : 'rename', editing ? 'preview.render' : 'preview.edit');
    ui.save.hidden = ui.discard.hidden = !doc;
    ui.save.disabled = ui.discard.disabled = !changed || saving;
    const pinned = changed && latest?.path !== file.path;
    ui.hint.hidden = !changed;
    say(ui.hint, pinned ? 'preview.pinned' : changed ? 'preview.unsaved' : '');
  }

  async function render() {
    const mine = token;
    status();
    if (kindOf(file.name) !== 'markdown' || editing) { ui.body.replaceChildren(ui.area); find.refresh(); return; }
    try {
      const html = await api.preview.markdown(ui.area.value);
      if (mine !== token || editing) return;
      const view = h('div', { class: 'markdown', tabindex: '0' });
      view.innerHTML = html; // Das Backend maskiert eingebettetes HTML.
      // Links dürfen die Oberfläche nicht wegnavigieren.
      for (const type of ['click', 'auxclick']) view.addEventListener(type, (e) => { if (e.target.closest('a')) e.preventDefault(); });
      ui.body.replaceChildren(view);
      find.refresh();
    } catch (e) { showError(tr('preview.failed'), e); }
  }

  function media(kind, src) {
    const failed = () => message('preview.mediaFailed');
    if (kind === 'image') return h('img', { src, alt: file.name, onerror: failed });
    if (kind === 'video') return h('video', { src, controls: true, preload: 'metadata', onerror: failed });
    return h('iframe', { src, title: file.name });
  }

  async function load(next) {
    const mine = ++token;
    file = next; doc = null;
    status();
    if (!next) { message('preview.none'); return; }
    message('preview.loading');
    const kind = kindOf(next.name);
    try {
      if (kind === 'text' || kind === 'markdown') {
        const read = await api.preview.read(next.path);
        if (mine !== token) return;
        ui.area.value = read.text;
        doc = { ...read, text: ui.area.value };
        ui.area.scrollTop = 0;
        await render();
      } else {
        await api.preview.allow(next.path);
        if (mine !== token) return;
        // Der Zusatz lädt eine geänderte Datei neu statt aus dem Zwischenspeicher.
        ui.body.replaceChildren(media(kind, `${api.preview.url(next.path)}?v=${next.mtime}`));
      }
    } catch (e) {
      if (mine !== token) return;
      const p = h('p', { class: 'empty' }, tr(e.message));
      ui.body.replaceChildren(p);
      find.refresh();
    }
  }

  // Solange Änderungen offen sind, bleibt die Vorschau bei ihrer Datei.
  function update(next) {
    if (!isOpen) return;
    latest = next;
    if (dirty() || saving) { status(); return; }
    if (next?.path === file?.path && next?.mtime === file?.mtime && next?.size === file?.size) return;
    if (next?.path !== file?.path) editing = false;
    load(next);
  }

  async function write(text, expected) {
    try {
      return await api.preview.write(file.path, text, doc.crlf, expected);
    } catch (e) {
      if (e.message !== 'err.changed_on_disk') throw e;
      const choice = await ask({ title: tr('preview.changedTitle', file.name), body: tr(e.message), buttons: [{ label: tr('preview.overwrite'), value: 'ok', kind: 'danger' }] });
      return choice === 'ok' ? api.preview.write(file.path, text, doc.crlf, null) : null;
    }
  }

  // Liefert true, wenn nichts Ungespeichertes übrig ist.
  async function save() {
    if (saving) return false;
    if (!dirty()) return true;
    saving = true; status();
    const text = ui.area.value;
    try {
      const done = await write(text, doc.mtime);
      if (!done) return false;
      doc = { ...doc, text, mtime: done.mtime };
      const same = latest?.path === file.path;
      file = { ...file, mtime: done.mtime, size: done.size };
      if (same) latest = file;
      toast(tr('preview.saved', file.name));
      return !dirty();
    } catch (e) {
      showError(tr('preview.saveFailed'), e);
      return false;
    } finally {
      saving = false; status();
    }
  }

  function discard() {
    ui.area.value = doc.text;
    // Neu lesen: Die Datei kann sich inzwischen geändert haben oder die Auswahl gewechselt sein.
    if (latest?.path !== file.path) editing = false;
    load(latest);
  }

  // Fragt vor dem Verlassen nach; false heißt: weiter bearbeiten.
  async function leave() {
    if (!dirty()) return true;
    if ($('#dialog').open) return false;
    const choice = await ask({ title: tr('preview.leaveAsk', file.name), buttons: [{ label: tr('preview.discard'), value: 'discard', kind: 'danger' }, { label: tr('preview.save'), value: 'save', kind: 'primary' }] });
    return choice === 'save' ? save() : choice === 'discard';
  }

  // Alles hinter der Vollansicht ist gesperrt, damit weder Tab noch Klick dorthin gelangen.
  function setFull(on) {
    full = on;
    el.classList.toggle('full', on);
    const behind = [$('.titlebar'), $('#jobs'), ...[...el.parentElement.children].filter((n) => n !== el)];
    for (const node of behind) node.inert = on;
    // In der Vollansicht ersetzt die Kopfzeile die Titelleiste zum Verschieben des Fensters.
    for (const node of [head, ui.name]) node.toggleAttribute('data-tauri-drag-region', on);
    setIcon(ui.full, on ? 'collapse' : 'expand', on ? 'preview.fullExit' : 'preview.full');
    if (on) window.preview.focus();
  }

  window.preview = {
    isFull: () => full,
    isOpen: () => isOpen,
    contains: (node) => el.contains(node),
    update,
    open() { isOpen = true; el.hidden = false; latest = null; load(null); },
    async close() {
      if (!(await leave())) return false;
      setFull(false); find.close();
      isOpen = false; el.hidden = true; token++; file = null; doc = null; latest = null;
      ui.body.replaceChildren();
      return true;
    },
    focus() { (ui.body.querySelector('textarea, .markdown, video, iframe') ?? ui.save).focus(); },
  };

  // Läuft vor dem Tastaturkürzel-Handler in files.js (Skriptreihenfolge).
  document.addEventListener('keydown', (e) => {
    if (!isOpen || currentView !== 'files' || $('#dialog').open) return;
    if (e.key === 'Escape' && (find.isOpen() || full)) {
      e.preventDefault(); e.stopImmediatePropagation();
      if (find.isOpen()) find.close(); else setFull(false);
      return;
    }
    const mod = api.platform === 'darwin' ? e.metaKey : e.ctrlKey;
    if (!mod) return;
    const key = e.key.toLowerCase();
    if (key === 's') { e.preventDefault(); save().then(() => update(latest)); }
    if (key === 'f' && !e.shiftKey && (full || el.contains(e.target))) { e.preventDefault(); find.open(); }
  });
  document.addEventListener('lang', () => { if (isOpen) status(); });
  api.onClose(leave);
})();
