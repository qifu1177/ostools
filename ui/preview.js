'use strict';
// Vorschau anstelle eines der beiden Fenster: Bild, Video, PDF, Word, Excel, PowerPoint, SQLite, Markdown, HTML und Text (PNG, JPEG, Word, Excel, PowerPoint, Markdown, HTML und Text bearbeitbar).
(() => {
  const api = window.api;
  const KINDS = {
    image: ['png', 'jpg', 'jpeg', 'gif', 'webp', 'bmp', 'svg', 'ico', 'avif'],
    video: ['mp4', 'm4v', 'mov', 'webm', 'ogv'],
    pdf: ['pdf'],
    docx: ['docx'],
    xlsx: ['xlsx', 'xlsm'],
    pptx: ['pptx', 'pptm', 'ppsx'],
    sqlite: ['db', 'sqlite', 'sqlite3', 'db3'],
    markdown: ['md', 'markdown', 'mdown', 'mkd'],
    html: ['html', 'htm'],
  };
  // Nur diese Bildformate lassen sich bearbeiten und wieder speichern.
  const EDITABLE = { png: 'image/png', jpg: 'image/jpeg', jpeg: 'image/jpeg' };
  const imageType = (name) => EDITABLE[name.slice(name.lastIndexOf('.') + 1).toLowerCase()];
  // Alles Übrige wird als Text versucht; das Backend weist Binärdateien ab.
  const kindOf = (name) => {
    const ext = name.slice(name.lastIndexOf('.') + 1).toLowerCase();
    return Object.keys(KINDS).find((k) => KINDS[k].includes(ext)) ?? 'text';
  };

  // Diese Arten sind Text mit eigener Ansicht.
  const RENDERED = ['markdown', 'html'];
  // Diese Grenzen darf der Nutzer für die gezeigte Datei aufheben.
  const TOO_BIG = ['err.too_big', 'err.docx_too_big', 'err.xlsx_too_big', 'err.pptx_too_big', 'err.image_too_big'];

  let isOpen = false;
  let file = null;      // gezeigter Eintrag
  let latest = null;    // zuletzt ausgewählter Eintrag
  let doc = null;       // { text, crlf, mtime } bei Text und Markdown, { mtime } beim Bearbeiten eines Bilds
  let picture = null;   // Bildeditor
  let office = null;    // Word-, Excel- oder PowerPoint-Editor; store(path) liefert das Speichern des jetzigen Stands
  let database = null;  // SQLite-Ansicht
  let sheet = 0;        // gezeigtes Blatt einer Excel-Datei
  let sheetPage = 0;    // gezeigte Zeilenseite darin
  let sheetColPage = 0; // und Spaltenseite
  let editing = false;  // Markdown, HTML: Quelltext statt Ansicht; Bild, Word, Excel, PowerPoint: Editor statt Anzeige
  let saving = false;
  let agreed = null;    // Pfad der Datei, die trotz Größe geöffnet werden soll
  let token = 0;
  let pages = 0;

  const el = $('#preview');
  const button = (icon, key, run, cls = '') => iconBtn(icon, key, run, `ib ${cls}`);
  const editor = createEditor();
  const ui = {
    name: h('strong'),
    copy: button('copy', 'files.copyPath', () => api.copyText(file.path).then(() => toast(tr('files.pathCopied'))).catch((e) => toast(e.message))),
    mode: button('rename', 'preview.edit', () => toggleMode()),
    discard: button('discard', 'preview.discard', () => discard()),
    save: button('save', 'preview.save', () => save().then(() => update(latest)), 'primary'),
    hint: h('p', { class: 'note', role: 'status' }),
    body: h('div', { class: 'preview-body' }),
  };
  editor.onChange(() => status());
  const find = createFind(ui.body, editor);
  let full = false;     // Vorschau füllt das ganze Fenster
  ui.full = button('expand', 'preview.full', () => setFull(!full));
  const head = h('div', { class: 'preview-head' }, ui.name, ui.copy, find.button, ui.mode, ui.discard, ui.save, ui.full);
  el.replaceChildren(head, find.bar, ui.hint, ui.body);
  translate(el);

  const dirty = () => (picture || office ? (picture ?? office).dirty() : doc !== null && doc.text !== undefined && !editor.same(doc.text));
  const say = (node, key) => { node.dataset.i18n = key; node.textContent = key ? tr(key) : ''; };
  const message = (key) => { const p = h('p', { class: 'empty' }); say(p, key); ui.body.replaceChildren(p); find.refresh(); };

  function status() {
    const changed = dirty();
    if (picture) picture.el.inert = saving;
    if (office) office.el.inert = saving;
    ui.name.textContent = file?.name ?? tr('preview.title');
    ui.name.title = file?.path ?? '';
    ui.copy.hidden = !file || kindOf(file.name) !== 'image';
    ui.mode.hidden = !file || !(imageType(file.name) || ['docx', 'xlsx', 'pptx'].includes(kindOf(file.name)) || (doc && RENDERED.includes(kindOf(file.name))));
    setIcon(ui.mode, editing ? 'eye' : 'rename', editing ? 'preview.render' : 'preview.edit');
    ui.save.hidden = ui.discard.hidden = !doc;
    ui.save.disabled = ui.discard.disabled = !changed || saving;
    const pinned = changed && latest?.path !== file.path;
    ui.hint.hidden = !changed;
    const unsaved = !picture ? 'preview.unsaved' : imageType(file.name) === 'image/jpeg' ? 'img.lossJpeg' : 'img.lossPng';
    say(ui.hint, pinned ? 'preview.pinned' : changed ? unsaved : '');
  }

  async function render() {
    const mine = token;
    status();
    if (!RENDERED.includes(kindOf(file.name)) || editing) { editor.mount(ui.body); translate(ui.body); find.refresh(); return; }
    try {
      if (kindOf(file.name) === 'html') {
        await api.preview.page(file.path, editor.value);
        if (mine !== token || editing) return;
        ui.body.replaceChildren(page());
        find.refresh();
        return;
      }
      const html = await api.preview.markdown(editor.value);
      if (mine !== token || editing) return;
      show(html);
    } catch (e) { showError(tr('preview.failed'), e); }
  }

  // Zeigt HTML aus dem Backend (Markdown, Word), das Text aus der Datei dort maskiert.
  function show(html) {
    const view = h('div', { class: 'markdown', tabindex: '0' });
    view.innerHTML = html;
    // Links dürfen die Oberfläche nicht wegnavigieren.
    for (const type of ['click', 'auxclick']) view.addEventListener(type, (e) => { if (e.target.closest('a')) e.preventDefault(); });
    ui.body.replaceChildren(view);
    find.refresh();
  }

  // Die Seite kommt über preview:// und läuft mit Skripten, aber ohne eigenen Ursprung: kein Weg zur App.
  function page() {
    const src = `${api.preview.pageUrl(file.name)}?v=${++pages}`; // lädt auch bei gleichem Namen neu
    return h('iframe', { class: 'page', sandbox: 'allow-scripts allow-forms', title: file.name, src });
  }

  async function toggleMode() {
    if (RENDERED.includes(kindOf(file.name))) { editing = !editing; render(); return; }
    if (!(await leave())) return;
    editing = latest?.path === file.path && !editing;
    load(latest);
  }

  const force = () => agreed === file.path;

  async function edit(mine) {
    const read = await api.preview.readImage(file.path, force());
    if (mine !== token) return;
    const image = await createImageEditor(read.bytes, imageType(file.name), () => status(), () => update(latest));
    if (mine !== token) return;
    picture = image;
    doc = { mtime: read.mtime };
    ui.body.replaceChildren(image.el);
    find.refresh();
    status();
  }

  async function editWord(mine) {
    const opened = await api.preview.docxOpen(file.path, force());
    if (mine !== token) return;
    const word = createDocxEditor(opened.html, () => { status(); find.update(); });
    office = { ...word, store: (path) => { const blocks = word.blocks(); const big = force(); return (expected) => api.preview.docxSave(path, blocks, expected, big); } };
    doc = { mtime: opened.mtime };
    ui.body.replaceChildren(office.el);
    find.refresh();
    status();
  }

  async function showSheets(mine) {
    const opened = await api.preview.xlsxOpen(file.path, force());
    if (mine !== token) return;
    const view = createXlsxView(opened.sheets, {
      editing, start: sheet, startPage: sheetPage, startColPage: sheetColPage, changed: () => { status(); find.update(); },
      onShow: (i, at, atCol) => { sheet = i; sheetPage = at; sheetColPage = atCol; },
    });
    if (editing) {
      office = { ...view, store: (path) => { const changes = view.changes(); const big = force(); return (expected) => api.preview.xlsxSave(path, changes, expected, big); } };
      doc = { mtime: opened.mtime };
    }
    ui.body.replaceChildren(view.el);
    find.refresh();
    status();
  }

  async function showSlides(mine) {
    const opened = await api.preview.pptxOpen(file.path, force());
    if (mine !== token) return;
    if (!opened.slides.length) { message('preview.empty'); return; }
    const view = createPptxView(opened, { editing, changed: () => { status(); find.update(); } });
    if (editing) {
      office = { ...view, store: (path) => { const changes = view.changes(); const big = force(); return (expected) => api.preview.pptxSave(path, changes, expected, big); } };
      doc = { mtime: opened.mtime };
    }
    ui.body.replaceChildren(view.el);
    find.refresh();
    status();
  }

  async function showDatabase(mine) {
    const tables = await api.preview.sqliteSchema(file.path);
    if (mine !== token) return;
    database = createSqliteView(file.path, file.name, tables);
    ui.body.replaceChildren(database.el);
    find.refresh();
  }

  function closeDatabase() { database?.close(); database = null; }

  function media(kind, src) {
    const failed = () => message('preview.mediaFailed');
    if (kind === 'image') return h('img', { src, alt: file.name, onerror: failed });
    if (kind === 'video') return h('video', { src, controls: true, preload: 'metadata', onerror: failed });
    return h('iframe', { src, title: file.name });
  }

  async function load(next) {
    const mine = ++token;
    file = next; doc = null; picture = null; office = null;
    closeDatabase();
    // Die Zustimmung verfällt, sobald eine andere Datei gezeigt wird.
    if (next?.path !== agreed) agreed = null;
    status();
    if (!next) { message('preview.none'); return; }
    message('preview.loading');
    const kind = kindOf(next.name);
    try {
      if (kind === 'text' || RENDERED.includes(kind)) {
        const read = await api.preview.read(next.path, force());
        if (mine !== token) return;
        editor.load(read.text);
        doc = { ...read, text: editor.snapshot() };
        await render();
      } else if (kind === 'docx' && editing) {
        await editWord(mine);
      } else if (kind === 'docx') {
        const html = await api.preview.docx(next.path, force());
        if (mine !== token) return;
        if (html) show(html); else message('preview.empty');
      } else if (kind === 'xlsx') {
        await showSheets(mine);
      } else if (kind === 'sqlite') {
        await showDatabase(mine);
      } else if (kind === 'pptx') {
        await showSlides(mine);
      } else if (editing && imageType(next.name)) {
        await edit(mine);
      } else {
        await api.preview.allow(next.path);
        if (mine !== token) return;
        // Der Zusatz lädt eine geänderte Datei neu statt aus dem Zwischenspeicher.
        ui.body.replaceChildren(media(kind, `${api.preview.url(next.path)}?v=${next.mtime}`));
      }
    } catch (e) {
      if (mine !== token) return;
      if (TOO_BIG.includes(e.message) && !force()) askAnyway(next, e.message);
      else ui.body.replaceChildren(h('p', { class: 'empty' }, tr(e.message)));
      find.refresh();
    }
  }

  // Die Frage steht in der Vorschau statt in einem Dialog, damit das Blättern durch die Dateien nicht stockt.
  function askAnyway(next, reason) {
    const yes = h('button', { class: 'anyway', 'data-i18n': 'preview.openAnyway', onclick: () => { agreed = next.path; load(next); } });
    const box = h('div', { class: 'empty' }, h('p', { 'data-i18n': reason }), h('p', { 'data-i18n': 'preview.anywayAsk' }), yes);
    translate(box);
    ui.body.replaceChildren(box);
  }

  // Solange Änderungen offen sind, bleibt die Vorschau bei ihrer Datei.
  function update(next) {
    if (!isOpen) return;
    latest = next;
    if (dirty() || saving || picture?.busy()) { status(); return; }
    if (next?.path === file?.path && next?.mtime === file?.mtime && next?.size === file?.size) return;
    // Eigene Änderungen ändern die Datei: SQL und Ergebnis bleiben stehen, nur die Tabellen werden neu gelesen.
    if (database && next?.path === file.path) { file = next; database.refresh(); return; }
    if (next?.path !== file?.path) { editing = false; sheet = 0; sheetPage = 0; sheetColPage = 0; }
    load(next);
  }

  // put(expected) speichert; null überschreibt ohne Prüfung.
  async function write(put, expected) {
    try {
      return await put(expected);
    } catch (e) {
      if (e.message !== 'err.changed_on_disk') throw e;
      const choice = await ask({ title: tr('preview.changedTitle', file.name), body: tr(e.message), buttons: [{ label: tr('preview.overwrite'), value: 'ok', kind: 'danger' }] });
      return choice === 'ok' ? put(null) : null;
    }
  }

  // Liefert true, wenn nichts Ungespeichertes übrig ist.
  async function save() {
    if (saving) return false;
    if (!dirty()) return true;
    saving = true; status();
    const snapshot = editor.snapshot();
    const { path } = file;
    try {
      const image = picture ? await picture.encode() : null;
      const store = office?.store(path);
      const text = image || store ? null : snapshot.toString();
      const put = image
        ? (expected) => api.preview.writeImage(path, image.bytes, expected, force())
        : store ?? ((expected) => api.preview.write(path, text, doc.crlf, expected));
      const done = await write(put, doc.mtime);
      if (!done) return false;
      image?.commit();
      doc = image ? { mtime: done.mtime } : { ...doc, text: snapshot, mtime: done.mtime };
      const same = latest?.path === file.path;
      file = { ...file, mtime: done.mtime, size: done.size };
      if (same) latest = file;
      toast(tr('preview.saved', file.name));
      // Word, Excel, PowerPoint: Der Editor gilt nur für den gelesenen Stand, also neu lesen.
      if (store) {
        const scroller = () => $('.docx-page, .xlsx-grid, .pptx', ui.body);
        const { scrollTop, scrollLeft } = scroller();
        await load(file);
        scroller()?.scrollTo(scrollLeft, scrollTop);
      }
      return !dirty();
    } catch (e) {
      showError(tr('preview.saveFailed'), e);
      return false;
    } finally {
      saving = false; status();
    }
  }

  function discard() {
    // Neu lesen: Die Datei kann sich inzwischen geändert haben oder die Auswahl gewechselt sein.
    if (picture || office || latest?.path !== file.path) editing = false;
    load(latest);
  }

  // Fragt vor dem Verlassen nach; false heißt: weiter bearbeiten.
  async function leave() {
    if (saving) { toast(tr('preview.saving')); return false; }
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
      isOpen = false; el.hidden = true; token++; file = null; doc = null; picture = null; office = null; latest = null; agreed = null;
      closeDatabase();
      ui.body.replaceChildren();
      return true;
    },
    focus() { (ui.body.querySelector('.cm-content, .markdown, .docx-p[contenteditable], td[contenteditable], .pptx-p[contenteditable], .xlsx-grid, .pptx, .sqlite select, canvas, video, iframe, .anyway') ?? ui.save).focus(); },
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
    // WebKit lässt den Fokus nach einem Knopfdruck auf body.
    const inEditor = full || el.contains(e.target) || e.target === document.body;
    if ((key === 'z' || key === 'y') && picture && !saving && inEditor) {
      e.preventDefault();
      if (key === 'y' || e.shiftKey) picture.redo(); else picture.undo();
    }
    if (key === 's') { e.preventDefault(); save().then(() => update(latest)); }
    if (key === 'f' && !e.shiftKey && (full || el.contains(e.target))) { e.preventDefault(); find.open(); }
  });
  document.addEventListener('lang', () => { if (isOpen) status(); });
  api.onClose(leave);
})();
