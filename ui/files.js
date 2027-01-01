'use strict';
(() => {
  const api = window.api;
  const ROW = 28;
  const CELL = { w: 104, h: 96 };   // Rasterzelle; Höhe wie in style.css
  const mod = (e) => (api.platform === 'darwin' ? e.metaKey : e.ctrlKey);
  const COLS = ['files.name', 'files.size', 'files.modified'];
  let collator;
  let dateFmt;
  function formats() {
    collator = new Intl.Collator(locale(), { numeric: true, sensitivity: 'base' });
    dateFmt = new Intl.DateTimeFormat(locale(), { day: '2-digit', month: '2-digit', year: 'numeric', hour: '2-digit', minute: '2-digit' });
  }
  function size(n) {
    if (n < 1024) return `${n} B`;
    const u = ['KB', 'MB', 'GB', 'TB', 'PB']; let i = -1;
    do { n /= 1024; i++; } while (n >= 1023.5 && i < u.length - 1);
    return `${n.toLocaleString(locale(), { maximumFractionDigits: n < 10 ? 1 : 0 })} ${u[i]}`;
  }
  const things = (n) => trn('files.items', n);
  const isZip = (x) => !x.dir && /\.zip$/i.test(x.name);

  let places = { folders: [], drives: [] };
  let focus = 0;
  let clip = null;          // { paths, mode }
  let drag = null;          // { kind: 'items', paths } | { kind: 'tab', pane, index }
  let showHidden = false;
  let split = 0.5;          // Anteil des linken Fensters
  let started = false;

  const newTab = (path) => ({ path, back: [], fwd: [], sel: new Set(), cur: -1, anchor: -1, filter: '', regex: false, content: false, scroll: 0, data: null, error: '', token: 0, deep: false, hits: null, busy: false, job: null });
  const panes = [0, 1].map((i) => ({ i, tabs: [], active: 0, sort: { key: 'name', dir: 1 }, grid: false, view: [], el: $(`.pane[data-pane="${i}"]`), ui: {} }));
  const tabOf = (p) => p.tabs[p.active];
  const other = (p) => panes[1 - p.i];
  const selected = (p) => { const t = tabOf(p); return p.view.filter((e) => t.sel.has(e.name)); };
  const focusPane = (p) => { const t = tabOf(p); if (t.tool) t.tool.focus(); else p.ui.list.focus(); };

  function persist() {
    // Terminal- und Git-Tabs werden nicht gespeichert: Die Shell endet mit der App.
    saved.files = { focus, showHidden, split, panes: panes.map((p) => {
      const folders = p.tabs.filter((t) => !t.tool);
      return { active: Math.max(0, folders.indexOf(tabOf(p))), sort: p.sort, grid: p.grid, tabs: (folders.length ? folders : p.tabs).map((t) => t.path) };
    }) };
    save();
  }

  // ---------- Aufbau eines Fensters ----------
  function build(p) {
    const u = p.ui;
    u.tabs = h('div', { class: 'tablist', role: 'tablist' });
    u.add = h('button', { class: 'add', 'data-i18n-title': 'files.newTabKey', 'data-i18n-aria': 'files.newTab', onclick: () => addTab(p) }, '+');
    // Terminal und Git gibt es nur im rechten Fenster.
    const addShell = p.i === 1 ? h('button', { class: 'add', 'data-i18n-title': 'term.new', 'data-i18n-aria': 'term.new', onclick: () => addTerminal(p) }, '>_') : null;
    const addRepo = p.i === 1 ? iconBtn('git', 'git.new', () => addGit(p), 'add') : null;
    u.shell = h('div', { class: 'tool-view' });
    u.mode = iconBtn('grid', 'files.grid', () => toggleGrid(p));
    u.mode.classList.add('viewmode');
    u.back = iconBtn('back', 'files.back', () => history(p, 'back', 'fwd'));
    u.fwd = iconBtn('fwd', 'files.forward', () => history(p, 'fwd', 'back'));
    u.up = iconBtn('up', 'files.up', () => goUp(p));
    u.crumbs = h('div', { class: 'crumbs', 'data-i18n-title': 'files.crumbsHint', onclick: (e) => { if (e.target === u.crumbs) editPath(p); } });
    u.places = h('select', { 'data-i18n-aria': 'files.choosePlace', onchange: () => {
      const v = u.places.value; const fav = u.places.selectedOptions[0]?.parentElement.hasAttribute('data-favorites'); u.places.value = '';
      if (v) { if (fav) openFavorite(p, v); else go(p, v); }
      u.list.focus();
    } });
    u.star = iconBtn('star', 'files.favorite', () => favorites.toggle([tabOf(p).path]));
    u.where = h('div', { class: 'where' }, u.back, u.fwd, u.up, u.crumbs, iconBtn('reload', 'files.reload', () => load(p)), u.star, u.places);
    u.rename = iconBtn('rename', 'files.rename', () => doRename(p), 'ib');
    u.trash = iconBtn('trash', 'files.delete', () => doTrash(p), 'ib');
    u.preview = iconBtn('eye', 'preview.titleKey', () => togglePreview(p), 'ib');
    u.preview.hidden = true; // erscheint erst, wenn eine Datei gewählt ist (buttons)
    u.preview.setAttribute('aria-pressed', 'false');
    u.filter = h('input', { type: 'search', 'data-i18n-placeholder': 'files.filter', 'data-i18n-aria': 'files.filterLabel', oninput: () => { const t = tabOf(p); t.filter = u.filter.value; t.sel.clear(); runSearch(p, t); arrange(p); } });
    u.regex = h('button', { class: 'ib', 'data-i18n-title': 'files.regex', 'data-i18n-aria': 'files.regex', onclick: () => toggleRegex(p) }, '.*');
    u.deep = iconBtn('search', 'files.search', () => toggleSearch(p));
    u.content = iconBtn('lines', 'files.content', () => toggleContent(p), 'ib');
    u.cols = ['name', 'size', 'mtime'].map((k, i) => h('button', { onclick: () => { p.sort = { key: k, dir: p.sort.key === k ? -p.sort.dir : 1 }; arrange(p); persist(); } }));
    u.list = h('div', { class: 'list', tabindex: '0', role: 'listbox', 'aria-multiselectable': 'true', 'data-i18n-aria': 'files.list' });
    u.space = h('div'); u.rows = h('div'); u.empty = h('div', { class: 'empty' });
    u.list.append(u.space, u.rows, u.empty);
    u.foot = h('div', { class: 'foot' }, h('span'), h('span'));
    u.head = h('div', { class: 'cols' }, u.cols);
    p.el.replaceChildren(
      h('div', { class: 'tabs' }, u.tabs, u.add, ...(addShell ? [addShell, addRepo] : []), u.mode), u.where,
      h('div', { class: 'actions' }, iconBtn('newFolder', 'files.newFolder', () => doMkdir(p), 'ib'), iconBtn('newFile', 'files.newFileKey', () => doMkfile(p), 'ib'), u.rename, u.trash, u.preview, h('div', { class: 'find' }, u.filter, u.regex, u.deep, u.content)),
      u.head, u.list, u.foot, u.shell);
    translate(p.el);

    p.el.addEventListener('mousedown', () => setFocus(p.i), true);
    p.el.addEventListener('focusin', () => setFocus(p.i));
    u.list.addEventListener('scroll', () => { tabOf(p).scroll = u.list.scrollTop; rows(p); });
    new ResizeObserver(() => rows(p)).observe(u.list);
    new ResizeObserver(() => showActiveTab(p)).observe(u.tabs);
    // Das Mausrad dreht nur senkrecht; in der Tab-Leiste soll es seitwärts scrollen.
    u.tabs.addEventListener('wheel', (e) => {
      if (u.tabs.scrollWidth <= u.tabs.clientWidth || Math.abs(e.deltaY) <= Math.abs(e.deltaX)) return;
      e.preventDefault(); u.tabs.scrollLeft += e.deltaY;
    }, { passive: false });
    u.list.addEventListener('mousedown', (e) => onDown(p, e));
    u.list.addEventListener('click', (e) => onClick(p, e));
    u.list.addEventListener('dblclick', (e) => { const x = entryAt(p, e); if (x && !mod(e) && !e.shiftKey) open(p, x); });
    u.list.addEventListener('contextmenu', (e) => onContext(p, e));
    u.list.addEventListener('auxclick', (e) => { const x = entryAt(p, e); if (e.button === 1 && x?.dir) addTab(p, x.path); });
    dragHandlers(p);
  }

  function fillPlaces(p) {
    const group = (label, l, name, fav) => (l.length ? h('optgroup', { label: tr(label), 'data-favorites': fav }, l.map((f) => h('option', { value: f.path, title: f.path }, name(f)))) : null);
    p.ui.places.replaceChildren(...[h('option', { value: '' }, tr('files.places')),
      group('favorites.title', favorites.list(), (f) => f.name, true),
      group('files.folders', places.folders, (f) => tr(f.name)),
      group('files.drives', places.drives, (f) => tr(f.name))].filter(Boolean));
  }
  function paintStar(p) {
    const on = favorites.has(tabOf(p).path);
    setIcon(p.ui.star, 'star', on ? 'files.unfavorite' : 'files.favorite');
    p.ui.star.setAttribute('aria-pressed', String(on));
  }
  // Ein Ordner wird geöffnet, eine Datei in ihrem Ordner gezeigt.
  async function openFavorite(p, path) {
    try { await api.files.list(path); go(p, path); } catch (e) {
      const name = path.split(/[\\/]/).pop();
      const dir = path.slice(0, -name.length - 1);
      const data = await api.files.list(!dir || dir.endsWith(':') ? path.slice(0, -name.length) : dir).catch(() => null);
      const x = data?.entries.find((y) => y.name === name && !y.dir);
      if (!x) { showError(tr('files.cannotOpen', path), e); return; }
      if (x.hidden && !showHidden) toggleHidden();
      showInFolder(p, x);
    }
  }

  function setFocus(i) {
    if (focus !== i) { focus = i; persist(); }
    panes.forEach((p) => p.el.classList.toggle('active', p.i === i));
    $('.transfer').classList.toggle('left', i === 1);
    buttons();
  }
  function buttons() {
    const p = panes[focus]; if (!tabOf(p)) return;
    const none = !selected(p).length;
    const blocked = preview.isOpen() || Boolean(tabOf(other(p))?.tool);
    $('#do-copy').disabled = none || blocked; $('#do-move').disabled = none || blocked;
    const s = selected(p);
    $('#do-zip').disabled = none || blocked; $('#do-unzip').disabled = none || blocked || !s.every(isZip);
    const to = tabOf(other(p))?.path;
    $('#do-zip').title = tr('files.zipTo', to); $('#do-unzip').title = tr('files.unzipTo', to);
    $('#do-copy').title = `${tr('files.copyTo', to)} (F5)`; $('#do-move').title = `${tr('files.moveTo', to)} (F6)`;
    for (const q of panes) {
      if (!tabOf(q)) continue;
      const sel = selected(q); const n = sel.length;
      q.ui.rename.disabled = n !== 1; q.ui.trash.disabled = !n; q.ui.preview.hidden = n !== 1 || sel[0].dir;
    }
    if (preview.isOpen()) { const s = selected(source()); preview.update(s.length === 1 && !s[0].dir ? s[0] : null); }
  }

  // ---------- Breite der Fenster ----------
  // Gewichte ab 1fr, sonst bleibt Platz frei, sobald ein Fenster an seiner Mindestbreite (style.css) steht.
  function applySplit(value) {
    split = Math.min(0.99, Math.max(0.01, Number(value) || 0.5));
    $('.panes').style.setProperty('--left', `${split * 100}fr`);
    $('.panes').style.setProperty('--right', `${100 - split * 100}fr`);
  }
  // Ziehen an der mittleren Spalte; die Knöpfe darin bleiben Knöpfe.
  function splitHandlers() {
    const bar = $('.transfer'); let grab = null; // Abstand des Zeigers zum linken Rand der Spalte
    bar.addEventListener('pointerdown', (e) => {
      if (e.button !== 0 || e.target.closest('button')) return;
      grab = e.clientX - bar.getBoundingClientRect().left; bar.setPointerCapture(e.pointerId);
    });
    bar.addEventListener('pointermove', (e) => {
      if (grab === null) return;
      const all = $('.panes').getBoundingClientRect();
      applySplit((e.clientX - grab - all.left) / (all.width - bar.offsetWidth));
    });
    bar.addEventListener('lostpointercapture', () => {
      if (grab === null) return;
      grab = null;
      // Den sichtbaren Anteil merken, nicht den über die Mindestbreite hinaus gezogenen.
      const [a, b] = panes.map((p) => (p.el.hidden ? $('#preview') : p.el).offsetWidth);
      applySplit(a / (a + b)); persist();
    });
    bar.addEventListener('dblclick', (e) => { if (!e.target.closest('button')) { applySplit(0.5); persist(); } });
  }

  // ---------- Vorschau ----------
  let covered = 1;          // Fenster, an dessen Stelle die Vorschau steht
  let shown = 0;            // Fenster, dessen Auswahl sie zeigt
  const source = () => panes[shown];
  // from: das Fenster, dessen Vorschau-Knopf gedrückt wurde; fehlt bei F3 und dem Knopf in der Mitte.
  async function togglePreview(from) {
    if (!started) return;
    if (!preview.isOpen()) {
      // Die Knöpfe der Fenster zeigen die Vorschau immer links. Sonst ersetzt sie das jeweils andere Fenster;
      // Terminal und Git haben keine Auswahl und werden selbst ersetzt.
      covered = from ? 0 : tabOf(panes[focus]).tool ? focus : 1 - focus;
      shown = from ? from.i : 1 - covered;
      $('#preview').classList.toggle('left', covered === 0);
      preview.open();
    } else if (!(await preview.close())) return;
    panes[covered].el.hidden = preview.isOpen();
    for (const b of [$('#do-preview'), ...panes.map((p) => p.ui.preview)]) b.setAttribute('aria-pressed', String(preview.isOpen()));
    // Offen geht der Fokus ins sichtbare Fenster, danach zurück zu dem mit der gezeigten Datei.
    const next = preview.isOpen() ? panes[1 - covered] : source();
    setFocus(next.i); focusPane(next);
  }
  $('#do-preview').onclick = () => togglePreview();

  // ---------- Tabs ----------
  function addTab(p, path = tabOf(p).path) { p.tabs.splice(p.active + 1, 0, newTab(path)); switchTab(p, p.active + 1); }
  function addTerminal(p) {
    const t = newTab(tabOf(panes[0]).path); // Die Shell startet im Ordner des linken Fensters.
    // Endet die Shell (exit), schließt sich ihr Tab, ohne den Fokus aus dem anderen Fenster zu holen.
    t.tool = terminals.create(t.path, () => { const i = p.tabs.indexOf(t); if (i >= 0) closeTab(p, i, focus === p.i); });
    p.tabs.splice(p.active + 1, 0, t); switchTab(p, p.active + 1);
  }
  function addGit(p) {
    const t = newTab(tabOf(panes[0]).path); // Gezeigt wird das Repository des Ordners im linken Fenster.
    t.tool = gitView.create(t.path);
    p.tabs.splice(p.active + 1, 0, t); switchTab(p, p.active + 1);
  }
  // Die Knöpfe in der Mitte: Terminal und Git liegen rechts, dafür muss die Vorschau weichen.
  async function openRight(add) {
    if (!started) return;
    if (preview.isOpen()) await togglePreview();
    if (!preview.isOpen()) add(panes[1]);
  }
  $('#do-term').onclick = () => openRight(addTerminal);
  $('#do-git').onclick = () => openRight(addGit);
  function closeTab(p, i, grab = true) {
    const gone = p.tabs[i];
    if (p.tabs.length === 1) {
      if (!gone.tool) { toast(tr('files.lastTab')); return; }
      p.tabs.push(newTab(gone.path));
    }
    stopSearch(gone);
    const act = tabOf(p); p.tabs.splice(i, 1); gone.tool?.dispose();
    const k = p.tabs.indexOf(act);
    switchTab(p, k >= 0 ? k : Math.min(i, p.tabs.length - 1), grab);
  }
  // Nur Ordner-Tabs: Terminal und Git bleiben offen, damit nichts Laufendes oder Angefangenes verloren geht.
  const closesWithOthers = (t, keep) => t !== keep && !t.tool;
  function closeOtherTabs(p, keep) {
    const gone = p.tabs.filter((t) => closesWithOthers(t, keep));
    p.tabs = p.tabs.filter((t) => !closesWithOthers(t, keep));
    gone.forEach((t) => { stopSearch(t); t.tool?.dispose(); });
    switchTab(p, p.tabs.indexOf(keep));
  }
  function switchTab(p, i, grab = true) { p.active = i; persist(); show(p); load(p); if (grab && currentView === 'files') focusPane(p); }
  function moveTab(from, index, to, at) {
    if (from === to) {
      const act = tabOf(from); const [t] = from.tabs.splice(index, 1);
      from.tabs.splice(at > index ? at - 1 : at, 0, t); from.active = from.tabs.indexOf(act); persist(); drawTabs(from); return;
    }
    if (from.tabs.length === 1) { toast(tr('files.lastTabPane')); return; }
    const tool = from.tabs[index].tool;
    if (tool && to.i !== 1) { toast(tr(`${tool.kind}.rightOnly`)); return; }
    const act = tabOf(from); const [t] = from.tabs.splice(index, 1);
    const k = from.tabs.indexOf(act);
    from.active = k >= 0 ? k : Math.min(index, from.tabs.length - 1);
    to.tabs.splice(at, 0, t); to.active = at;
    persist(); show(from); load(from); show(to); load(to); setFocus(to.i);
  }
  const folderName = (t) => t.data?.name || t.path.split(/[\\/]/).filter(Boolean).pop() || t.path;
  const tabName = (t) => (t.tool ? `${tr(`${t.tool.kind}.title`)}: ${folderName(t)}` : folderName(t));
  function drawTabs(p) {
    p.ui.tabs.replaceChildren(...p.tabs.map((t, i) => {
      const el = h('div', { class: 'tab', role: 'tab', 'aria-selected': String(i === p.active), draggable: 'true', title: t.path, onauxclick: (e) => { if (e.button === 1) closeTab(p, i); } },
        h('button', { class: 'label', onclick: () => { if (i !== p.active) switchTab(p, i); } }, tabName(t)),
        p.tabs.length > 1 || t.tool ? h('button', { class: 'close', 'aria-label': tr('files.closeTab', tabName(t)), title: tr('files.closeTabKey'), onclick: () => closeTab(p, i) }, '×') : null);
      el.addEventListener('contextmenu', (e) => {
        e.preventDefault();
        openMenu(e.clientX, e.clientY, [{ label: tr('files.closeOtherTabs'), disabled: !p.tabs.some((o) => closesWithOthers(o, t)), run: () => closeOtherTabs(p, t) }]);
      });
      el.addEventListener('dragstart', (e) => { drag = { kind: 'tab', pane: p, index: i }; e.dataTransfer.setData('text/plain', t.path); e.dataTransfer.effectAllowed = 'move'; e.stopPropagation(); });
      dropZone(el, () => (t.tool ? null : t.path), (d) => { const r = el.getBoundingClientRect(); moveTab(d.pane, d.index, p, d.x > r.left + r.width / 2 ? i + 1 : i); });
      return el;
    }));
    // Nur bei einem Wechsel nachführen, sonst springt die Leiste beim Neuladen vom Scrollen zurück.
    const shown = `${p.active}/${tabName(tabOf(p))}`;
    if (p.shownTab !== shown) { p.shownTab = shown; showActiveTab(p); }
  }
  function showActiveTab(p) { p.ui.tabs.querySelector('[aria-selected=true]')?.scrollIntoView({ block: 'nearest', inline: 'nearest' }); }

  // ---------- Laden und Navigieren ----------
  async function load(p, { select } = {}) {
    const t = tabOf(p); if (t.tool) return;
    const token = ++t.token; const asked = t.path;
    try {
      const data = await api.files.list(asked);
      if (token !== t.token || t.path !== asked) return;
      t.data = data; t.path = data.path; t.error = '';
    } catch (e) {
      if (token !== t.token || t.path !== asked) return;
      t.data = null; t.error = e.message; t.sel.clear();
    }
    if (select) { t.sel = new Set(select); }
    if (tabOf(p) !== t) return;
    if (t.deep && !t.busy) runSearch(p, t, true); // Treffer können sich geändert haben
    api.files.watch(p.i, t.path);
    show(p);
    if (select?.length) reveal(p, p.view.findIndex((x) => x.name === select[0]));
  }
  function reset(t) { stopSearch(t); t.deep = false; t.content = false; t.hits = null; t.sel.clear(); t.cur = -1; t.anchor = -1; t.filter = ''; t.scroll = 0; t.data = null; t.error = ''; }
  async function go(p, path, select) {
    const t = tabOf(p); if (path === t.path && !t.error) { load(p, { select }); return; }
    t.back.push(t.path); t.fwd = []; t.path = path; reset(t); persist(); await load(p, { select }); persist();
  }
  function history(p, from, to) {
    const t = tabOf(p); if (!t[from].length) return;
    t[to].push(t.path); t.path = t[from].pop(); reset(t); persist(); load(p);
  }
  function goUp(p) {
    const t = tabOf(p); const d = t.data;
    if (d?.parent) go(p, d.parent, [d.name]);
    else if (t.error && t.back.length) history(p, 'back', 'fwd');
  }
  function open(p, x) { if (x.dir) go(p, x.path); else api.files.open(x.path).catch((e) => showError(tr('files.cannotOpen', x.name), e)); }
  function editPath(p) {
    const t = tabOf(p); const field = h('input', { 'aria-label': tr('files.path'), spellcheck: 'false' }); field.value = t.path;
    let over = false;
    const finish = (ok) => { if (over) return; over = true; const v = field.value; field.replaceWith(p.ui.crumbs); if (ok && v.trim()) { go(p, v.trim()); p.ui.list.focus(); } };
    field.onkeydown = (e) => { e.stopPropagation(); if (e.key === 'Enter') finish(true); if (e.key === 'Escape') { finish(false); p.ui.list.focus(); } };
    field.onblur = () => finish(false);
    p.ui.crumbs.replaceWith(field); field.focus(); field.select();
  }

  // ---------- Suche in Unterordnern ----------
  const searching = (t) => t.deep && Boolean(t.filter.trim());
  const baseName = (x) => x.path.split(/[\\/]/).pop();
  // Unter den Treffern können ein Ordner und sein Inhalt zugleich ausgewählt sein; dann zählt nur der Ordner.
  const outer = (paths) => paths.filter((x) => !paths.some((y) => x.startsWith(y) && '/\\'.includes(x[y.length] || '-')));
  function stopSearch(t) {
    clearTimeout(t.timer);
    if (t.job) api.cancel(t.job).catch(() => {});
    t.job = null; t.busy = false;
  }
  // keep: die alten Treffer bleiben stehen, bis die neuen da sind.
  function runSearch(p, t, keep = false) {
    stopSearch(t);
    if (!keep || !searching(t)) t.hits = null;
    if (!searching(t)) return;
    const id = crypto.randomUUID(); t.job = id; t.busy = true;
    t.timer = setTimeout(async () => {
      let hits;
      try { hits = await api.files.search(id, t.path, t.filter.trim(), t.regex, t.content, showHidden); } catch (e) { hits = { entries: [], error: e.message }; }
      if (t.job !== id) return;
      t.job = null; t.busy = false; t.hits = hits;
      if (tabOf(p) === t) update(p);
    }, 250); // nicht bei jedem Tastendruck die Platte durchlaufen
  }
  // Neue Treffer sortieren sich ein; Cursor und Anker bleiben dabei auf ihrem Eintrag.
  function update(p) {
    const t = tabOf(p); const cur = p.view[t.cur]?.name; const anchor = p.view[t.anchor]?.name;
    arrange(p);
    t.cur = p.view.findIndex((x) => x.name === cur); t.anchor = p.view.findIndex((x) => x.name === anchor);
    rows(p);
  }
  // Zwischenstände der laufenden Suche. Beim Auffrischen (keep) bleiben die alten Treffer bis zum Ende stehen.
  api.files.onSearch(({ id, entries }) => panes.forEach((p) => p.tabs.forEach((t) => {
    if (t.job !== id || (t.hits && !t.hits.partial)) return;
    t.hits = { partial: true, entries: (t.hits?.entries || []).concat(entries) };
    // Während des Ziehens nicht neu zeichnen, sonst bräche es ab.
    if (tabOf(p) === t && !drag) update(p);
  })));
  function toggleSearch(p, on = !tabOf(p).deep) {
    const t = tabOf(p); t.deep = on; if (!on) t.content = false; t.sel.clear(); t.cur = -1; t.anchor = -1;
    runSearch(p, t); show(p); p.ui.filter.focus();
  }
  // Die Suche im Inhalt läuft immer auch durch die Unterordner.
  function toggleContent(p) {
    const t = tabOf(p); t.content = !t.content; toggleSearch(p, t.content || t.deep);
  }
  function toggleRegex(p) {
    const t = tabOf(p); t.regex = !t.regex; t.sel.clear(); t.cur = -1; t.anchor = -1;
    runSearch(p, t); show(p); p.ui.filter.focus();
  }

  // ---------- Anzeigen ----------
  // Wie die Suche in files.rs: ohne * und ? reicht ein Teil des Namens, mit ihnen gilt das Muster für den ganzen Namen,
  // mit regex ist die Eingabe ein regulärer Ausdruck. Bei einem ungültigen Ausdruck kommt null zurück.
  function matcher(query, regex) {
    if (regex) {
      try { const re = new RegExp(query, 'iu'); return (name) => re.test(name); } catch { return null; }
    }
    const q = query.toLowerCase();
    if (!/[*?]/.test(q)) return (name) => name.toLowerCase().includes(q);
    const pattern = [...q];
    return (name) => {
      const chars = [...name.toLowerCase()];
      let p = 0; let n = 0; let star = null; // Stelle nach dem letzten * und wie weit es bisher reicht
      while (n < chars.length) {
        if (pattern[p] === '*') star = { after: ++p, end: n };
        else if (pattern[p] === '?' || pattern[p] === chars[n]) { p++; n++; }
        else if (star) { p = star.after; n = ++star.end; }
        else return false;
      }
      return pattern.slice(p).every((c) => c === '*');
    };
  }
  function show(p) {
    const t = tabOf(p); const u = p.ui; const d = t.data;
    drawTabs(p);
    p.el.classList.toggle('tool', Boolean(t.tool));
    if (t.tool) { p.view = []; t.tool.attach(u.shell); buttons(); return; }
    u.shell.replaceChildren();
    paintStar(p);
    u.back.disabled = !t.back.length; u.fwd.disabled = !t.fwd.length; u.up.disabled = !(d?.parent || t.error);
    u.crumbs.replaceChildren(h('div', { class: 'trail' }, (d?.crumbs || [{ name: t.path, path: t.path }]).map((c) => {
      const b = h('button', { class: c.name === '/' ? 'root' : '', onclick: () => go(p, c.path) }, c.name); dropZone(b, () => c.path); return b;
    })));
    if (u.filter.value !== t.filter) u.filter.value = t.filter;
    u.regex.setAttribute('aria-pressed', String(t.regex));
    u.deep.setAttribute('aria-pressed', String(t.deep));
    u.content.setAttribute('aria-pressed', String(t.content));
    u.filter.dataset.i18nPlaceholder = t.content ? 'files.contentField' : t.deep ? 'files.searchField' : 'files.filter';
    u.filter.placeholder = tr(u.filter.dataset.i18nPlaceholder);
    u.list.classList.toggle('grid', p.grid); u.head.classList.toggle('grid', p.grid);
    u.mode.setAttribute('aria-pressed', String(p.grid));
    arrange(p);
    u.list.scrollTop = t.scroll; rows(p);
  }
  function arrange(p) {
    const t = tabOf(p); if (t.tool) return;
    const { key, dir } = p.sort; const q = t.filter.trim();
    // Suchtreffer hat das Backend schon gefiltert.
    const match = matcher(q, t.regex);
    const found = searching(t) ? t.hits?.entries || [] : (t.data?.entries || []).filter((x) => (showHidden || !x.hidden) && (!q || match?.(x.name)));
    p.view = found
      .sort((a, b) => (b.dir - a.dir) || (key === 'name' ? 0 : a[key] - b[key]) * dir || collator.compare(a.name, b.name) * (key === 'name' ? dir : 1));
    const names = new Set(p.view.map((x) => x.name));
    for (const n of t.sel) if (!names.has(n)) t.sel.delete(n);
    if (t.cur >= p.view.length) t.cur = p.view.length - 1;
    p.ui.cols.forEach((b, i) => {
      const k = ['name', 'size', 'mtime'][i]; b.classList.toggle('sorted', key === k);
      b.textContent = tr(COLS[i]) + (key === k ? (dir > 0 ? ' ▲' : ' ▼') : '');
    });
    const e = p.ui.empty; e.hidden = p.view.length > 0 || (!t.data && !t.error);
    e.textContent = t.error ? tr(t.error) : searching(t) ? tr(t.busy ? 'files.searching' : t.hits?.error || 'files.noHits') : tr(q ? (match ? 'files.noMatch' : 'err.regex') : 'files.emptyFolder');
    rows(p); 
  }
  // Einträge je Zeile und Zeilenhöhe; die Liste ist ein Raster mit einer Spalte.
  const layout = (p) => (p.grid ? { per: Math.max(1, Math.floor(p.ui.list.clientWidth / CELL.w)), high: CELL.h } : { per: 1, high: ROW });
  // Nur sichtbare Zeilen zeichnen, damit auch Ordner mit vielen tausend Dateien flüssig bleiben
  function rows(p) {
    const t = tabOf(p); if (!t || t.tool) return;
    const { per, high } = layout(p);
    p.ui.space.style.height = `${Math.ceil(p.view.length / per) * high}px`;
    const from = Math.max(0, Math.floor(p.ui.list.scrollTop / high) - 6) * per;
    const to = Math.min(p.view.length, from + (Math.ceil(p.ui.list.clientHeight / high) + 12) * per);
    const out = [];
    for (let i = from; i < to; i++) {
      const x = p.view[i]; const sel = t.sel.has(x.name);
      const el = h('div', {
        class: `row${x.dir ? ' dir' : ''}${sel ? ' sel' : ''}${i === t.cur ? ' cur' : ''}${x.locked ? ' locked' : ''}${x.excerpt ? ' found' : ''}${clip?.mode === 'move' && clip.paths.includes(x.path) ? ' cut' : ''}`,
        role: 'option', 'aria-selected': String(sel), 'data-i': String(i), draggable: 'true', title: x.excerpt ? `${x.path}\n${x.excerpt}` : searching(t) ? x.path : x.name,
        style: { top: `${Math.floor(i / per) * high}px`, ...(p.grid && { left: `${(i % per) * 100 / per}%`, width: `${100 / per}%` }) },
      }, h('div', { class: 'name' }, svg(x.dir ? ICONS.folder : ICONS.file), h('span', {}, x.name + (x.link ? tr('files.link') : '')), x.excerpt ? h('span', { class: 'excerpt' }, x.excerpt) : null),
      h('div', { class: 'size' }, x.dir || x.locked ? '' : size(x.size)), h('div', { class: 'date' }, x.mtime ? dateFmt.format(x.mtime) : ''));
      if (x.dir) dropZone(el, () => x.path);
      out.push(el);
    }
    p.ui.rows.replaceChildren(...out);
    foot(p); buttons();
  }
  function foot(p) {
    const s = selected(p); const [a, b] = p.ui.foot.children; const d = tabOf(p).data;
    const bytes = s.reduce((n, x) => n + x.size, 0);
    a.textContent = s.length ? `${tr('files.selected', s.length, things(p.view.length))}${bytes ? `, ${size(bytes)}` : ''}` : things(p.view.length);
    const t = tabOf(p);
    if (searching(t) && t.busy) b.textContent = tr('files.searching');
    else if (searching(t) && t.hits?.truncated) b.textContent = tr('files.truncated', p.view.length);
    else b.textContent = d?.free != null ? tr('files.free', size(d.free)) : '';
  }
  function reveal(p, i) {
    if (i < 0) return; const t = tabOf(p); t.cur = i; t.anchor = i; scrollTo(p, i); rows(p);
  }
  function scrollTo(p, i) {
    const l = p.ui.list; const { per, high } = layout(p); const y = Math.floor(i / per) * high;
    if (y < l.scrollTop) l.scrollTop = y; else if (y + high > l.scrollTop + l.clientHeight) l.scrollTop = y + high - l.clientHeight;
  }
  function toggleGrid(p) {
    p.grid = !p.grid; persist(); show(p);
    scrollTo(p, Math.max(0, tabOf(p).cur)); rows(p); p.ui.list.focus();
  }

  // ---------- Auswahl ----------
  const indexAt = (e) => { const r = e.target.closest?.('.row'); return r ? Number(r.dataset.i) : -1; };
  const entryAt = (p, e) => p.view[indexAt(e)];
  const range = (p, a, b) => new Set(p.view.slice(Math.min(a, b), Math.max(a, b) + 1).map((x) => x.name));
  let downOnSelected = false;
  // Beim Drücken nur aria/Klassen anpassen, nicht neu zeichnen: sonst bräche ein beginnendes Ziehen ab.
  function mark(p) {
    const t = tabOf(p);
    for (const r of p.ui.rows.children) {
      const i = Number(r.dataset.i); const on = t.sel.has(p.view[i].name);
      r.classList.toggle('sel', on); r.classList.toggle('cur', i === t.cur); r.setAttribute('aria-selected', String(on));
    }
    foot(p); buttons();
  }
  function onDown(p, e) {
    if (e.button === 1) { e.preventDefault(); return; }
    const t = tabOf(p); const i = indexAt(e); downOnSelected = false;
    if (i < 0) { if (e.offsetX < p.ui.list.clientWidth && !mod(e) && !e.shiftKey) { t.sel.clear(); mark(p); } return; }
    const n = p.view[i].name;
    if (e.button === 2) { if (!t.sel.has(n)) t.sel = new Set([n]); t.cur = i; t.anchor = i; mark(p); return; }
    if (e.shiftKey) { t.sel = range(p, t.anchor < 0 ? i : t.anchor, i); t.cur = i; } else if (mod(e)) {
      if (t.sel.has(n)) downOnSelected = true; else t.sel.add(n);
      t.cur = i; t.anchor = i;
    } else { if (t.sel.has(n)) downOnSelected = true; else t.sel = new Set([n]); t.cur = i; t.anchor = i; }
    mark(p);
  }
  function onClick(p, e) {
    if (!downOnSelected || e.shiftKey) return; downOnSelected = false;
    const x = entryAt(p, e); if (!x) return; const t = tabOf(p);
    if (mod(e)) t.sel.delete(x.name); else t.sel = new Set([x.name]);
    mark(p);
  }

  // ---------- Ziehen und Ablegen ----------
  let hot = null;
  const heat = (el) => { if (hot !== el) { hot?.classList.remove('drop'); hot = el; el?.classList.add('drop'); } };
  document.addEventListener('dragend', (e) => {
    drag = null; heat(null);
    // Während des Ziehens wird nicht neu geladen; ein anderes Programm kann aber inzwischen verschoben haben.
    if (e.dataTransfer.native) panes.forEach((p) => load(p));
  });
  // Außerhalb von Ablageflächen: nichts tun (sonst öffnet Electron die Datei)
  document.addEventListener('dragover', (e) => { heat(null); e.preventDefault(); e.dataTransfer.dropEffect = 'none'; });
  document.addEventListener('drop', (e) => { e.preventDefault(); heat(null); drag = null; });

  function dropZone(el, target, onTab) {
    el.addEventListener('dragover', (e) => {
      if (drag?.kind === 'tab' && !onTab) return;
      if (drag?.kind !== 'tab' && target() === null) return;
      const outside = !drag && e.dataTransfer.types.includes('Files');
      if (!drag && !outside) return;
      if (drag?.kind === 'items' && drag.paths.includes(target())) return;
      e.preventDefault(); e.stopPropagation(); heat(el);
      e.dataTransfer.dropEffect = drag?.kind === 'tab' ? 'move' : e.shiftKey && !outside ? 'move' : 'copy';
    });
    el.addEventListener('drop', (e) => {
      const d = drag; const dest = target();
      if (d?.kind === 'tab') { if (!onTab) return; e.preventDefault(); e.stopPropagation(); heat(null); drag = null; onTab({ ...d, x: e.clientX }); return; }
      if (dest === null || (d && d.paths.includes(dest))) return;
      e.preventDefault(); e.stopPropagation(); heat(null); drag = null;
      const paths = d ? d.paths : [...e.dataTransfer.files].map((f) => api.files.pathOf(f)).filter(Boolean);
      if (!paths.length || (d && dest === d.dir)) return;
      if (mod(e)) transfer(paths, dest, 'copy');
      else if (e.shiftKey) transfer(paths, dest, 'move');
      else openMenu(e.clientX, e.clientY, [
        { label: tr('files.copyHere'), key: api.platform === 'darwin' ? '' : tr('key.ctrl'), run: () => transfer(paths, dest, 'copy') },
        { label: tr('files.moveHere'), key: tr('key.shift'), run: () => transfer(paths, dest, 'move') }]);
    });
  }
  function dragHandlers(p) {
    p.ui.list.addEventListener('dragstart', (e) => {
      const x = entryAt(p, e); if (!x) return;
      const s = selected(p); drag = { kind: 'items', paths: s.map((y) => y.path), dir: tabOf(p).path }; downOnSelected = false;
      e.dataTransfer.effectAllowed = 'copyMove'; e.dataTransfer.setData('text/plain', drag.paths.join('\n'));
      e.dataTransfer.paths = drag.paths; // dnd.js zieht sie auch in andere Programme
      const ghost = h('div', { style: { position: 'fixed', top: '-100px', padding: '6px 12px', background: 'var(--ink)', color: 'var(--deep)', borderRadius: '3px' } }, s.length === 1 ? s[0].name : things(s.length));
      document.body.append(ghost); e.dataTransfer.setDragImage(ghost, -10, 10); setTimeout(() => ghost.remove());
    });
    dropZone(p.ui.list, () => tabOf(p).path);
    dropZone(p.ui.tabs.parentElement, () => (tabOf(p).tool ? null : tabOf(p).path), (d) => moveTab(d.pane, d.index, p, p.tabs.length));
  }

  // ---------- Aktionen ----------
  async function refresh(select, dest) {
    await Promise.all(panes.map((p) => load(p, select && tabOf(p).path === dest ? { select } : {})));
  }
  async function transfer(paths, dest, mode) {
    const copy = mode === 'copy';
    paths = outer(paths);
    // Suchtreffer aus verschiedenen Ordnern können gleich heißen und würden sich am Ziel überschreiben.
    const names = paths.map((x) => x.split(/[\\/]/).pop().toLowerCase());
    if (new Set(names).size < names.length) { toast(tr('files.sameNames')); return; }
    try {
      let conflict = 'skip';
      const clash = await api.files.conflicts(paths, dest);
      if (clash.length) {
        conflict = await ask({
          title: clash.length === 1 ? tr('files.clashOne', clash[0].name) : tr('files.clashMany', clash.length),
          body: [tr('files.destination', dest), ...(clash.length > 1 ? [h('ul', {}, clash.slice(0, 50).map((c) => h('li', {}, c.name)), clash.length > 50 ? h('li', {}, tr('files.andMore', clash.length - 50)) : null)] : []), ...(clash.some((c) => c.dir) ? [tr('files.merge')] : [])],
          buttons: [{ label: tr('files.replace'), value: 'overwrite', kind: 'danger' }, { label: tr('files.skip'), value: 'skip' }, { label: tr('files.keepBoth'), value: 'rename', kind: 'primary' }],
        });
        if (!conflict) return;
      }
      const id = crypto.randomUUID();
      const label = h('span', {}, tr(copy ? 'files.copyingTo' : 'files.movingTo', things(paths.length), dest)); const bar = h('progress', { max: '1' });
      const job = h('div', { class: 'job' }, label, bar, iconBtn('close', 'dialog.cancel', () => api.cancel(id), 'ib'));
      const later = setTimeout(() => $('#jobs').append(job), 250); // kurze Aufträge blitzen nicht auf
      running.set(id, (u) => { if (u.total) bar.value = Math.min(1, u.done / u.total); label.textContent = `${tr(copy ? 'files.copy' : 'files.move')}: ${u.current}${u.total ? `, ${tr('files.progress', size(u.done), size(u.total))}` : ''}`; });
      let r;
      try { r = await api.files.transfer(id, { sources: paths, dest, mode, conflict }); } finally { clearTimeout(later); job.remove(); running.delete(id); }
      if (mode === 'move' && clip?.mode === 'move') clip = null;
      await refresh(paths.map((x) => x.split(/[\\/]/).pop()), dest);
      if (r.errors.length) {
        await ask({ title: tr(copy ? 'files.notCopied' : 'files.notMoved', things(r.errors.length)), body: [h('ul', {}, r.errors.slice(0, 100).map((x) => h('li', {}, `${x.name}: ${tr(x.why)}`))), copy ? tr('files.filesCopied', r.files) : tr('files.stayed')] });
      } else if (r.aborted) toast(tr(copy ? 'files.copyAborted' : 'files.moveAborted'));
      else toast(`${tr(copy ? 'files.copied' : 'files.moved', things(paths.length))}${r.skipped ? tr('files.skipped', r.skipped) : ''}${tr('files.end')}`);
    } catch (e) { showError(tr(copy ? 'files.copyFailed' : 'files.moveFailed'), e); refresh(); }
  }
  const running = new Map();
  api.files.onTransfer((u) => running.get(u.id)?.(u));

  // Der Tab im anderen Fenster, sofern dorthin geschrieben werden kann.
  function target(p) {
    if (preview.isOpen()) { toast(tr('preview.blocked')); return null; }
    const dest = tabOf(other(p));
    if (dest.tool) { toast(tr(`${dest.tool.kind}.blocked`)); return null; }
    if (dest.error) { showError(tr('files.noTarget'), new Error(dest.error)); return null; }
    return dest;
  }
  function send(mode) {
    const p = panes[focus]; const s = selected(p); if (!s.length) return;
    const dest = target(p); if (!dest) return;
    if (dest.path === tabOf(p).path) { toast(tr('files.sameFolder')); return; }
    transfer(s.map((x) => x.path), dest.path, mode);
  }
  $('#do-copy').onclick = () => send('copy');
  $('#do-move').onclick = () => send('move');

  // kind: 'zip' oder 'unzip'; das Ergebnis landet im anderen Fenster.
  async function archive(kind) {
    const p = panes[focus]; const s = selected(p);
    if (!s.length || (kind === 'unzip' && !s.every(isZip))) return;
    const dest = target(p)?.path; if (!dest) return;
    const paths = outer(s.map((x) => x.path));
    // Im Archiv dürfen auf oberster Ebene keine zwei Einträge gleich heißen.
    if (kind === 'zip' && new Set(paths.map((x) => x.split(/[\\/]/).pop())).size < paths.length) { toast(tr('files.sameNames')); return; }
    const id = crypto.randomUUID();
    const label = h('span', {}, tr(`files.${kind}ping`, things(paths.length), dest)); const bar = h('progress', { max: '1' });
    const job = h('div', { class: 'job' }, label, bar, iconBtn('close', 'dialog.cancel', () => api.cancel(id), 'ib'));
    const later = setTimeout(() => $('#jobs').append(job), 250);
    running.set(id, (u) => { if (u.total) bar.value = Math.min(1, u.done / u.total); label.textContent = `${tr(`files.${kind}`)}: ${u.current}, ${tr('files.progress', size(u.done), size(u.total))}`; });
    try {
      let r;
      try { r = await api.files[kind](id, paths, dest); } finally { clearTimeout(later); job.remove(); running.delete(id); }
      await refresh(r.names, dest);
      const skipped = r.skipped ? tr('files.skipped', r.skipped) : '';
      if (r.errors.length) await ask({ title: tr('files.notUnzipped', things(r.errors.length)), body: h('ul', {}, r.errors.slice(0, 100).map((x) => h('li', {}, `${x.name}: ${tr(x.why)}`))) });
      else if (r.aborted) toast(tr(`files.${kind}Aborted`));
      else toast(`${tr(`files.${kind}ped`, r.names.length === 1 ? tr('files.quoted', r.names[0]) : things(r.names.length))}${skipped}${tr('files.end')}`);
    } catch (e) { showError(tr(`files.${kind}Failed`), e); refresh(); }
  }
  $('#do-zip').onclick = () => archive('zip');
  $('#do-unzip').onclick = () => archive('unzip');

  async function doMkdir(p) {
    const dir = tabOf(p).path;
    const n = await ask({ title: tr('files.newFolder'), input: tr('files.newFolder'), buttons: [{ label: tr('files.create'), value: 'ok', kind: 'primary' }] });
    if (n === null) return;
    try { const name = await api.files.mkdir(dir, n); await refresh([name], dir); } catch (e) { showError(tr('files.mkdirFailed'), e); }
    p.ui.list.focus();
  }
  async function doMkfile(p) {
    const dir = tabOf(p).path;
    const n = await ask({ title: tr('files.newFile'), input: `${tr('files.newFile')}.txt`, buttons: [{ label: tr('files.create'), value: 'ok', kind: 'primary' }] });
    if (n === null) return;
    try { const name = await api.files.mkfile(dir, n); await refresh([name], dir); } catch (e) { showError(tr('files.mkfileFailed'), e); }
    p.ui.list.focus();
  }
  async function doRename(p) {
    const [x] = selected(p); if (!x || selected(p).length !== 1) return; const dir = tabOf(p).path;
    const old = baseName(x);
    const n = await ask({ title: tr('files.renameTitle', old), input: old, buttons: [{ label: tr('files.rename'), value: 'ok', kind: 'primary' }] });
    if (n === null || n === old) return;
    try { const name = await api.files.rename(x.path, n); await refresh([name], dir); } catch (e) { showError(tr('files.renameFailed'), e); }
    p.ui.list.focus();
  }
  async function doTrash(p) {
    const s = selected(p); if (!s.length) return;
    const what = s.length === 1 ? tr('files.quoted', s[0].name) : things(s.length);
    if (await ask({ title: tr('files.deleteAsk', what), body: tr('files.trashHint'), buttons: [{ label: tr('files.delete'), value: 'ok', kind: 'danger' }] }) !== 'ok') return;
    try {
      const bad = await api.files.trash(outer(s.map((x) => x.path))); await refresh();
      if (bad.length) ask({ title: tr('files.notDeleted', things(bad.length)), body: [h('ul', {}, bad.map((n) => h('li', {}, n))), tr('files.trashFailed')] });
      else toast(tr('files.deleted', things(s.length)));
    } catch (e) { showError(tr('files.deleteFailed'), e); }
    p.ui.list.focus();
  }
  function setClip(p, mode) { const s = selected(p); if (!s.length) return; clip = { paths: s.map((x) => x.path), mode }; panes.forEach(rows); toast(tr(mode === 'copy' ? 'files.markedCopy' : 'files.markedMove', things(s.length))); }
  function paste(p) { if (clip) transfer(clip.paths, tabOf(p).path, clip.mode); }

  function onContext(p, e) {
    e.preventDefault(); const x = entryAt(p, e); const s = selected(p); const there = other(p);
    const side = there.i ? 'Right' : 'Left';
    const blocked = preview.isOpen() || Boolean(tabOf(there).tool);
    const ctrl = (key) => `${tr('key.ctrl')}+${key}`;
    const favorite = (paths) => ({ label: tr(paths.every(favorites.has) ? 'files.unfavorite' : 'files.favorite'), run: () => favorites.toggle(paths) });
    openMenu(e.clientX, e.clientY, x ? [
      { label: tr('files.open'), key: 'Enter', run: () => open(p, x) },
      ...(x.dir ? [{ label: tr('files.openNewTab'), run: () => addTab(p, x.path) }, { label: tr(`files.open${side}`), disabled: preview.isOpen(), run: () => addTab(there, x.path) }] : []),
      ...(searching(tabOf(p)) ? [{ label: tr('files.showInFolder'), run: () => showInFolder(p, x) }] : []),
      { label: tr('files.reveal'), run: () => api.files.reveal(x.path) }, favorite(s.map((y) => y.path)), '-',
      { label: tr(`files.copy${side}`), key: 'F5', disabled: blocked, run: () => send('copy') }, { label: tr(`files.move${side}`), key: 'F6', disabled: blocked, run: () => send('move') },
      { label: tr(`files.zip${side}`), disabled: blocked, run: () => archive('zip') },
      ...(s.every(isZip) ? [{ label: tr(`files.unzip${side}`), disabled: blocked, run: () => archive('unzip') }] : []), '-',
      { label: tr('files.copy'), key: ctrl('C'), run: () => setClip(p, 'copy') }, { label: tr('files.cut'), key: ctrl('X'), run: () => setClip(p, 'move') },
      { label: tr('files.copyPath'), run: () => { api.copyText(s.map((y) => y.path).join('\n')); toast(tr('files.pathCopied')); } }, '-',
      { label: tr('files.rename'), key: 'F2', disabled: s.length !== 1, run: () => doRename(p) }, { label: tr('files.delete'), key: tr('key.del'), run: () => doTrash(p) },
    ] : [
      { label: tr('files.newFolder'), key: 'F7', run: () => doMkdir(p) }, { label: tr('files.newFile'), key: `${tr('key.shift')}+F4`, run: () => doMkfile(p) }, { label: tr('files.paste'), key: ctrl('V'), disabled: !clip, run: () => paste(p) }, favorite([tabOf(p).path]), '-',
      { label: tr(showHidden ? 'files.hideDot' : 'files.showDot'), key: ctrl('H'), run: toggleHidden },
    ]);
  }
  function toggleHidden() { showHidden = !showHidden; persist(); panes.forEach((p) => { runSearch(p, tabOf(p)); arrange(p); }); }
  // Der Pfad des Elternordners; die Wurzel behält ihren Trenner.
  function showInFolder(p, x) {
    const name = baseName(x); const dir = x.path.slice(0, -name.length - 1);
    const t = tabOf(p); stopSearch(t); t.deep = false; t.content = false; t.hits = null; t.filter = ''; t.sel.clear(); show(p);
    go(p, !dir || dir.endsWith(':') ? x.path.slice(0, -name.length) : dir, [name]);
  }

  // ---------- Tastatur ----------
  let typed = ''; let typedAt = 0;
  document.addEventListener('keydown', (e) => {
    if (currentView !== 'files' || $('#dialog').open || !started) return;
    const p = panes[focus]; const t = tabOf(p); const k = e.key; const m = mod(e);
    const done = () => e.preventDefault();
    const cycle = () => switchTab(p, (p.active + (e.shiftKey ? -1 : 1) + p.tabs.length) % p.tabs.length);
    // Im Terminal gehören die Tasten der Shell; nur die Tab-Tasten kommen hier an (terminal.js).
    if (e.target.closest?.('.term-host')) {
      const app = api.platform === 'darwin' ? e.metaKey : e.ctrlKey && e.shiftKey;
      if (app && k.toLowerCase() === 't') { done(); addTab(p); }
      if (app && k.toLowerCase() === 'w') { done(); closeTab(p, p.active); }
      if (e.ctrlKey && k === 'Tab') { done(); cycle(); }
      return;
    }
    if (k === 'F3') { done(); return togglePreview(); }
    if (preview.isFull()) return; // Die Fenster dahinter reagieren nicht.
    // Im Editor gelten die gewohnten Tasten des Textfelds.
    if (preview.contains(e.target)) { if (k === 'Escape') focusPane(panes[1 - covered]); return; }
    if (k === 'F5') { done(); return send('copy'); }
    if (k === 'F6') { done(); return send('move'); }
    if (k === 'F7' && !t.tool) { done(); return doMkdir(p); }
    if (k === 'F4' && e.shiftKey && !t.tool) { done(); return doMkfile(p); }
    if (m && k === 't') { done(); return addTab(p); }
    if (m && k === 'w') { done(); return closeTab(p, p.active); }
    if (e.ctrlKey && k === 'Tab') { done(); return cycle(); }
    if (t.tool) return;
    if (m && k === 'l') { done(); return editPath(p); }
    if (m && e.shiftKey && k.toLowerCase() === 'f') { done(); return toggleSearch(p, true); }
    if (m && k === 'f') { done(); return p.ui.filter.focus(); }
    if (m && k === 'h') { done(); return toggleHidden(); }
    if (e.target.matches('input')) {
      if (e.target !== p.ui.filter) return;
      if (k === 'Escape') { stopSearch(t); t.deep = false; t.content = false; t.hits = null; t.filter = ''; show(p); p.ui.list.focus(); }
      if (t.deep && (k === 'Enter' || k === 'ArrowDown')) { done(); p.ui.list.focus(); }
      return;
    }
    if (e.altKey && k === 'ArrowLeft') { done(); return history(p, 'back', 'fwd'); }
    if (e.altKey && k === 'ArrowRight') { done(); return history(p, 'fwd', 'back'); }
    if (document.activeElement !== p.ui.list) return;
    if (k === 'Tab' && !e.shiftKey) { done(); return preview.isOpen() ? preview.focus() : focusPane(other(p)); }
    if (k === 'F2') { done(); return doRename(p); }
    if (k === 'Delete') { done(); return doTrash(p); }
    if (k === 'Backspace') { done(); return goUp(p); }
    if (k === 'Enter') { done(); const x = p.view[t.cur]; if (x) open(p, x); return; }
    if (m && k === 'a') { done(); t.sel = new Set(p.view.map((x) => x.name)); return mark(p); }
    if (m && k === 'c') { done(); return setClip(p, 'copy'); }
    if (m && k === 'x') { done(); return setClip(p, 'move'); }
    if (m && k === 'v') { done(); return paste(p); }
    const { per, high } = layout(p);
    const page = Math.max(1, Math.floor(p.ui.list.clientHeight / high) - 1) * per;
    const step = { ArrowDown: per, ArrowUp: -per, PageDown: page, PageUp: -page, Home: -1e9, End: 1e9, ...(p.grid && { ArrowLeft: -1, ArrowRight: 1 }) }[k];
    if (step && p.view.length) {
      done(); const i = p.grid && t.cur < 0 && k !== 'End' ? 0 : Math.max(0, Math.min(p.view.length - 1, t.cur + step));
      if (e.shiftKey) { if (t.anchor < 0) t.anchor = i; t.sel = range(p, t.anchor, i); } else { t.sel = new Set([p.view[i].name]); t.anchor = i; }
      t.cur = i; scrollTo(p, i); return rows(p);
    }
    if (k === ' ' && p.view[t.cur]) { done(); const n = p.view[t.cur].name; if (!t.sel.delete(n)) t.sel.add(n); return mark(p); }
    if (k.length === 1 && !m && !e.altKey) { // Anfangsbuchstaben springen zum Eintrag
      const now = Date.now(); typed = now - typedAt > 800 ? k : typed + k; typedAt = now;
      const i = p.view.findIndex((x) => x.name.toLowerCase().startsWith(typed.toLowerCase()));
      if (i >= 0) { t.sel = new Set([p.view[i].name]); reveal(p, i); }
    }
  });

  api.files.onChanged(({ pane, dir }) => { const p = panes[pane]; if (tabOf(p)?.path === dir && !drag && !running.size) load(p); });

  // ---------- Start ----------
  async function start() {
    const state = await api.loadState().catch(() => null);
    canSave = true;
    // Vor dem nächsten await: Ein Speichern dazwischen darf die Passwörter nicht leeren.
    initPasswords(state?.passwords);
    favorites.init(state?.favorites);
    places = await api.files.places().catch(() => places);
    const home = places.folders[0]?.path || places.drives[0]?.path || '/';
    initSettings(state?.settings);
    saved.gitSide = state?.gitSide;
    initApi(state?.api);
    initPgsql(state?.postgres);
    initBrowser(state?.browser);
    formats();
    const s = state?.files; showHidden = Boolean(s?.showHidden);
    applySplit(s?.split); splitHandlers();
    panes.forEach((p) => {
      const sp = s?.panes?.[p.i];
      p.tabs = (sp?.tabs?.length ? sp.tabs : [p.i ? places.folders.find((f) => f.name === 'place.downloads')?.path || home : home]).map(newTab);
      p.active = Math.min(sp?.active || 0, p.tabs.length - 1);
      if (sp?.sort) p.sort = sp.sort;
      p.grid = Boolean(sp?.grid);
      build(p);
      fillPlaces(p);
      show(p); load(p);
    });
    started = true;
    setFocus(s?.focus === 1 ? 1 : 0);
    showView(['files', 'api', 'pgsql', 'browser', 'passwords', 'settings'].includes(state?.view) ? state.view : 'ports');
  }
  document.addEventListener('view', (e) => { if (e.detail === 'files' && started) { panes.forEach(rows); focusPane(panes[focus]); } });
  document.addEventListener('favorites', () => { if (started) panes.forEach((p) => { fillPlaces(p); if (!tabOf(p).tool) paintStar(p); }); });
  document.addEventListener('lang', () => {
    if (!started) return;
    formats();
    panes.forEach((p) => { fillPlaces(p); show(p); });
  });
  start();
})();
