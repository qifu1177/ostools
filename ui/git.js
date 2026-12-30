'use strict';
// Git-Tab nach dem Vorbild von Git Extensions: Seitenbaum, Revisionsgraph, Commit-Details und Commit-Ansicht.
(() => {
  const api = window.api;
  const LANE = 12; const ROW = 24; const COLORS = 6;
  const views = new Set();
  const mod = (e) => (api.platform === 'darwin' ? e.metaKey : e.ctrlKey);
  const date = (seconds) => new Intl.DateTimeFormat(locale(), { dateStyle: 'short', timeStyle: 'short' }).format(seconds * 1000);

  // Verteilt die Revisionen auf Spuren. Jede Spur merkt sich, welchen Commit sie als nächsten erwartet.
  function layout(commits) {
    const lanes = [];
    const free = () => { const i = lanes.indexOf(null); return i < 0 ? lanes.length : i; };
    return commits.map((c) => {
      const before = [...lanes];
      let col = before.indexOf(c.hash);
      if (col < 0) col = free();
      lanes.forEach((h, i) => { if (h === c.hash) lanes[i] = null; });
      lanes[col] = null;
      const targets = c.parents.map((parent, n) => {
        let i = n ? lanes.indexOf(parent) : col;
        if (i < 0) i = free();
        lanes[i] = parent;
        return i;
      });
      const lines = [];
      before.forEach((h, i) => {
        if (h == null) return;
        if (h === c.hash) lines.push([i, 0, col, 0.5, i]);
        else { lines.push([i, 0, i, 0.5, i]); lines.push([i, 0.5, i, 1, i]); }
      });
      for (const i of targets) lines.push([col, 0.5, i, 1, i]);
      while (lanes.length && lanes[lanes.length - 1] == null) lanes.pop();
      return { col, lines, width: Math.max(before.length, lanes.length, col + 1) };
    });
  }

  function graph(row, width, artificial) {
    const ns = 'http://www.w3.org/2000/svg';
    const node = (tag, attrs) => { const el = document.createElementNS(ns, tag); for (const [k, v] of Object.entries(attrs)) el.setAttribute(k, v); return el; };
    const s = node('svg', { class: 'git-graph', width: width * LANE, height: ROW, 'aria-hidden': 'true' });
    const x = (i) => i * LANE + LANE / 2;
    for (const [a, y1, b, y2, color] of row.lines) s.append(node('path', { class: `lane${color % COLORS}`, d: `M${x(a)} ${y1 * ROW}L${x(b)} ${y2 * ROW}` }));
    const dot = artificial ? node('rect', { x: x(row.col) - 4, y: ROW / 2 - 4, width: 8, height: 8 }) : node('circle', { cx: x(row.col), cy: ROW / 2, r: 4 });
    dot.setAttribute('class', `dot lane${row.col % COLORS}`); s.append(dot);
    return s;
  }

  const conflicted = (c) => [c.index, c.work].includes('U') || (c.index === c.work && 'AD'.includes(c.index));
  const unstagedOf = (status) => status.filter((c) => c.work !== ' ' || conflicted(c)).map((c) => ({ path: c.path, from: null, code: conflicted(c) ? 'U' : c.work }));
  const stagedOf = (status) => status.filter((c) => !' ?'.includes(c.index) && !conflicted(c)).map((c) => ({ path: c.path, from: c.from, code: c.index }));

  function diffView(text) {
    const lines = text.split('\n');
    if (lines[lines.length - 1] === '') lines.pop();
    let inHunk = false;
    return lines.map((line) => {
      if (line.startsWith('diff ')) inHunk = false;
      if (line.startsWith('@@')) { inHunk = true; return h('div', { class: 'hunk' }, line); }
      const kind = !inHunk ? 'meta' : line[0] === '+' ? 'add' : line[0] === '-' ? 'del' : '';
      return h('div', { class: kind }, line || ' ');
    });
  }

  // Liste, in der man mit Klick (auch mit Strg/Umschalt) und Pfeiltasten auswählt.
  function picker(cls, label, onPick, onRun) {
    const el = h('div', { class: cls, tabindex: '0', role: 'listbox', 'data-i18n-aria': label });
    const state = { el, keys: [], sel: new Set(), cur: null };
    const mark = () => [...el.children].forEach((row) => {
      const on = state.sel.has(row.dataset.key);
      row.classList.toggle('sel', on); row.setAttribute('aria-selected', String(on));
    });
    state.select = (key, e) => {
      if (e?.shiftKey && state.cur !== null) {
        const [a, b] = [state.keys.indexOf(state.cur), state.keys.indexOf(key)].sort((x, y) => x - y);
        state.sel = new Set(state.keys.slice(a, b + 1));
      } else if (e && mod(e)) { if (!state.sel.delete(key)) state.sel.add(key); state.cur = key; } else { state.sel = new Set([key]); state.cur = key; }
      mark(); onPick(key);
    };
    state.fill = (rows) => {
      state.keys = rows.map((r) => r.dataset.key);
      state.sel = new Set([...state.sel].filter((k) => state.keys.includes(k)));
      if (!state.keys.includes(state.cur)) state.cur = null;
      el.replaceChildren(...rows); mark();
    };
    state.clear = () => { state.sel.clear(); state.cur = null; mark(); };
    state.reveal = (key) => el.children[state.keys.indexOf(key)]?.scrollIntoView({ block: 'nearest' });
    el.addEventListener('click', (e) => { const row = e.target.closest('[data-key]'); if (row) state.select(row.dataset.key, e); });
    el.addEventListener('dblclick', (e) => { const row = e.target.closest('[data-key]'); if (row) onRun?.(row.dataset.key); });
    el.addEventListener('keydown', (e) => {
      if (e.key === 'Enter' && state.cur !== null) { e.preventDefault(); onRun?.(state.cur); return; }
      if (mod(e) && e.key === 'a') { e.preventDefault(); state.sel = new Set(state.keys); mark(); return; }
      const step = { ArrowDown: 1, ArrowUp: -1, Home: -1e9, End: 1e9 }[e.key];
      if (!step || !state.keys.length) return;
      e.preventDefault();
      const i = Math.max(0, Math.min(state.keys.length - 1, state.keys.indexOf(state.cur) + step));
      state.select(state.keys[i], e.shiftKey ? e : null); state.reveal(state.keys[i]);
    });
    return state;
  }

  const fileRow = (f) => h('div', { class: 'git-file', role: 'option', 'data-key': f.path, title: f.from ? `${f.from} → ${f.path}` : f.path },
    h('b', { class: `code c${f.code === '?' ? 'A' : f.code}` }, f.code), h('span', {}, f.from ? `${f.from} → ${f.path}` : f.path));

  function create(dir) {
    let repo = null; let error = ''; let busy = ''; let token = 0; let detailToken = 0; let diffToken = 0;
    let selected = null; // Hash, 'work' oder 'index'
    let details = null; let files = []; let committing = false; let tab = 'diff'; let side = true; let attached = false;
    const closed = new Set(['tags']);

    const button = (icon, key, run, label) => {
      const b = iconBtn(icon, key, run, label === undefined ? 'ib' : 'git-btn');
      if (label !== undefined) b.append(h('span', {}, label));
      return b;
    };
    const branchName = h('strong', { class: 'git-branch' });
    const toolbar = h('div', { class: 'git-toolbar' });
    const note = h('p', { class: 'git-note', role: 'status' });
    const opBar = h('div', { class: 'git-op', role: 'status' });
    const sideBox = h('div', { class: 'git-side' });
    // Breite der Seitenleiste; gilt für alle Git-Tabs und wird mit dem Zustand gespeichert.
    const sideGrip = h('div', { class: 'git-side-grip' });
    const applySide = () => { if (saved.gitSide) el.style.setProperty('--side', `${saved.gitSide}px`); else el.style.removeProperty('--side'); };
    sideGrip.addEventListener('pointerdown', (e) => { if (e.button === 0) sideGrip.setPointerCapture(e.pointerId); });
    sideGrip.addEventListener('pointermove', (e) => {
      if (!sideGrip.hasPointerCapture(e.pointerId)) return;
      const all = sideGrip.parentNode.getBoundingClientRect();
      saved.gitSide = Math.round(Math.max(80, Math.min(all.width * 0.6, e.clientX - all.left)));
      applySide();
    });
    sideGrip.addEventListener('lostpointercapture', () => save());
    sideGrip.addEventListener('dblclick', () => { saved.gitSide = null; applySide(); save(); });
    const empty = h('div', { class: 'empty' });

    // ---------- Verlauf ----------
    const revs = picker('git-revs', 'git.history', (key) => { drawCount(); showRevision(key); });
    let hits = new Set();
    const search = h('input', { type: 'search', spellcheck: 'false', 'data-i18n-placeholder': 'git.search', 'data-i18n-aria': 'git.search', oninput: () => find() });
    const count = h('span', { class: 'git-count', role: 'status' });
    const prevHit = button('up', 'git.searchPrev', () => step(-1));
    const nextHit = button('down', 'git.searchNext', () => step(1));
    const findBar = h('div', { class: 'git-find' }, search, count, prevHit, nextHit);
    search.addEventListener('keydown', (e) => {
      if (e.key === 'Enter') { e.preventDefault(); step(e.shiftKey ? -1 : 1); }
      else if (e.key === 'Escape') { e.preventDefault(); search.value = ''; find(); revs.el.focus(); }
    });
    const info = h('div', { class: 'git-info' });
    const changed = picker('git-files', 'git.tabDiff', () => showDiff(), (path) => openFile(changed, path, 'diff'));
    const diff = h('div', { class: 'git-diff', tabindex: '0' });
    const tabs = h('div', { class: 'git-tabs', role: 'tablist' });
    const bottom = h('div', { class: 'git-bottom' }, tabs, info, changed.el, diff);
    const grip = h('div', { class: 'git-grip' });
    const history = h('div', { class: 'git-main' }, findBar, revs.el, grip, bottom);
    grip.addEventListener('pointerdown', (e) => grip.setPointerCapture(e.pointerId));
    grip.addEventListener('pointermove', (e) => {
      if (!grip.hasPointerCapture(e.pointerId)) return;
      const all = history.getBoundingClientRect();
      bottom.style.flexBasis = `${Math.min(80, Math.max(20, (all.bottom - e.clientY) / all.height * 100))}%`;
    });

    // ---------- Commit-Ansicht ----------
    const unstaged = picker('git-files', 'git.unstaged', () => pickChange(unstaged, staged), (path) => stage([path]));
    const staged = picker('git-files', 'git.staged', () => pickChange(staged, unstaged), (path) => unstage([path]));
    const message = h('textarea', { rows: '4', spellcheck: 'true', placeholder: tr('git.message'), 'aria-label': tr('git.message'), oninput: () => commitState() });
    const amend = h('input', { type: 'checkbox', onchange: async () => {
      commitState();
      if (!amend.checked || message.value.trim() || !repo?.head) return;
      try { const d = await api.git.details(repo.root, repo.head); if (amend.checked && !message.value) message.value = d.message; } catch (e) { showError(tr('git.failed'), e); }
      commitState();
    } });
    const commitDiff = h('div', { class: 'git-diff', tabindex: '0' });
    // Auswahl einzelner Zeilen im Diff der Commit-Ansicht
    let lineDiff = null; // { target, text, picked, last }
    const lineBtn = h('button', { onclick: () => applyLines() });
    const discardBtn = h('button', { class: 'danger', onclick: () => discardLines() });
    const lineHint = h('span');
    const lineBar = h('div', { class: 'git-head git-lines', hidden: '' }, lineBtn, discardBtn, lineHint);
    // Sonst markiert Umschalt-Klick Text, statt Zeilen auszuwählen.
    commitDiff.addEventListener('mousedown', (e) => { if (e.shiftKey) e.preventDefault(); });
    commitDiff.addEventListener('click', (e) => pickLine(e));
    const unstagedHead = h('div', { class: 'git-head' }); const stagedHead = h('div', { class: 'git-head' });
    const amendLabel = h('span'); const commitBtn = h('button', { class: 'primary', onclick: () => commit(false) });
    const pushBtn = h('button', { onclick: () => commit(true) });
    const commitBox = h('div', { class: 'git-commit' },
      h('div', { class: 'git-changes' }, unstagedHead, unstaged.el, stagedHead, staged.el),
      h('div', { class: 'git-compose' }, lineBar, commitDiff, message,
        h('div', { class: 'git-commit-bar' }, h('label', { class: 'check' }, amend, amendLabel), pushBtn, commitBtn)));

    // ---------- Dateiverlauf und Blame ----------
    let file = null; // { path, list, tab }; solange gesetzt, verdeckt die Dateiansicht den Rest
    let fileToken = 0; let blameToken = 0;
    const fileRevs = picker('git-revs', 'git.fileHistory', () => showFile());
    const fileName = h('strong', { class: 'git-branch' });
    const backBtn = button('back', 'git.fileBack', () => closeFile());
    const fileTabs = h('div', { class: 'git-tabs', role: 'tablist' });
    const fileDiff = h('div', { class: 'git-diff', tabindex: '0' });
    const blameBox = h('div', { class: 'git-diff git-blame', tabindex: '0' });
    const fileBox = h('div', { class: 'git-main git-filehist' }, h('div', { class: 'git-find' }, backBtn, fileName), fileRevs.el,
      h('div', { class: 'git-bottom' }, fileTabs, fileDiff, blameBox));
    fileBox.addEventListener('keydown', (e) => { if (e.key === 'Escape') { e.preventDefault(); e.stopPropagation(); closeFile(); } });
    blameBox.addEventListener('click', (e) => {
      const hash = e.target.closest('[data-hash]')?.dataset.hash;
      if (!hash) return;
      if (!fileRevs.keys.includes(hash)) { toast(tr('git.notListed')); return; }
      fileRevs.select(hash); fileRevs.reveal(hash);
    });

    // Stand, ab dem der Verlauf einer Datei aus der Liste gelesen wird, und ihr Name in diesem Stand.
    function fileStart(list, path) {
      if (list === changed && selected !== 'work' && selected !== 'index') return { hash: selected, path };
      // Unversionierte Dateien kann git nicht blamen; umbenannte kennt HEAD nur unter dem alten Namen.
      const s = repo.status.find((c) => c.path === path);
      return !repo.head || !s || s.index === '?' ? null : { hash: repo.head, path: s.from || path };
    }
    // Eintrag für den noch nicht committeten Stand; nur, wenn der Verlauf bei HEAD beginnt.
    function pending(start) {
      const s = start.hash === repo.head && repo.status.find((c) => c.index !== '?' && (c.from || c.path) === start.path);
      if (!s) return null;
      const code = conflicted(s) ? 'U' : [s.index, s.work].includes('D') ? 'D' : s.from ? 'R' : [s.index, s.work].includes('A') ? 'A' : 'M';
      return { hash: 'work', path: s.path, from: s.from, code };
    }
    const revisionsOf = (f) => [pending(f.start), ...f.list].filter(Boolean);
    async function openFile(list, path, mode) {
      const start = fileStart(list, path);
      if (!start) { toast(tr('git.fileNone')); return; }
      const mine = ++fileToken;
      let revisions;
      try { revisions = await api.git.history(repo.root, start.hash, start.path); } catch (e) { showError(tr('git.failed'), e); return; }
      if (mine !== fileToken) return;
      const next = { start, list: revisions, tab: mode };
      if (!revisionsOf(next).length) { toast(tr('git.fileNone')); return; }
      file = next;
      fileRevs.clear(); draw();
      fileRevs.select(fileRevs.keys[0]); fileRevs.el.scrollTop = 0; fileRevs.el.focus();
    }
    function closeFile() { fileToken++; file = null; draw(); view.focus(); }
    function drawFile() {
      fileName.textContent = fileName.title = file.start.path;
      fileRevs.fill(revisionsOf(file).map((r) => {
        const work = r.hash === 'work';
        const subject = work ? tr('git.uncommitted') : r.subject;
        return h('div', { class: `git-rev${work ? ' artificial' : ''}`, role: 'option', 'data-key': r.hash, title: r.from ? `${subject}\n${r.from} → ${r.path}` : subject },
          h('b', { class: `code c${r.code}` }, r.code), h('span', { class: 'subject' }, subject),
          h('span', { class: 'author' }, r.author || ''), h('span', { class: 'date' }, work ? '' : date(r.time)), h('span', { class: 'id' }, work ? '' : r.hash.slice(0, 8)));
      }));
      // Nach einem Commit verschwindet der Eintrag „Nicht committet“.
      if (!fileRevs.cur) fileRevs.select(fileRevs.keys[0]);
    }
    function showFile() {
      const rev = file && revisionsOf(file).find((r) => r.hash === fileRevs.cur);
      if (!rev) return;
      fileTabs.replaceChildren(...['diff', 'blame'].map((id) => h('button', { role: 'tab', 'aria-selected': String(file.tab === id), onclick: () => { file.tab = id; showFile(); } },
        tr(id === 'diff' ? 'git.tabDiff' : 'git.blame'))));
      fileDiff.hidden = file.tab !== 'diff'; blameBox.hidden = file.tab !== 'blame';
      if (file.tab === 'diff') loadDiff(fileDiff, rev.hash === 'work' ? { kind: 'head', path: rev.path, from: rev.from } : { kind: 'commit', hash: rev.hash, path: rev.path, from: rev.from });
      else showBlame(rev);
    }
    async function showBlame(rev) {
      const mine = ++blameToken;
      const note = (text) => h('div', { class: 'meta' }, text);
      const key = `${locale()} ${rev.hash} ${rev.path}`;
      const same = blameBox.dataset.key === key;
      // Das Arbeitsverzeichnis kann sich jederzeit ändern und wird deshalb immer neu gelesen.
      if (same && rev.hash !== 'work') return;
      const top = same ? blameBox.scrollTop : 0;
      if (!same) { blameBox.dataset.key = ''; blameBox.replaceChildren(); }
      if (rev.code === 'D') { blameBox.replaceChildren(note(tr(rev.hash === 'work' ? 'git.blameGone' : 'git.blameDeleted'))); return; }
      let data;
      try { data = await api.git.blame(repo.root, rev.hash, rev.path); } catch (e) { if (mine === blameToken) blameBox.replaceChildren(note(tr(e.message))); return; }
      if (mine !== blameToken) return;
      // Die Angaben zum Commit stehen nur über der ersten Zeile eines Blocks.
      blameBox.replaceChildren(...data.lines.map((l, i) => {
        const first = l.hash !== data.lines[i - 1]?.hash;
        // Nur aus Nullen besteht die ID noch nicht committeter Zeilen.
        const work = /^0+$/.test(l.hash);
        const label = work ? tr('git.uncommitted') : `${l.hash.slice(0, 8)} ${l.author}`;
        return h('div', { class: first ? 'first' : '' },
          h('span', { class: 'who', 'data-hash': work ? 'work' : l.hash, title: work ? label : `${label}, ${date(l.time)}\n${l.subject}` }, first ? label : ''),
          h('span', { class: 'no' }, String(i + 1)), l.text);
      }), ...(data.truncated ? [note('…')] : []));
      blameBox.dataset.key = key; blameBox.scrollTop = top;
    }
    // Kontextmenü der Dateilisten
    for (const list of [changed, unstaged, staged]) {
      list.el.addEventListener('contextmenu', (e) => {
        e.preventDefault();
        const path = e.target.closest('[data-key]')?.dataset.key;
        if (!path) return;
        if (!list.sel.has(path)) list.select(path);
        const off = !fileStart(list, path);
        // Ignorieren lassen sich nur neue Dateien; bei Mehrfachauswahl alle neuen darin.
        const fresh = list === unstaged ? unstagedOf(repo.status).filter((f) => f.code === '?' && list.sel.has(f.path)).map((f) => f.path) : [];
        // Je ein Eintrag für jeden Ordner über der angeklickten neuen Datei, vom obersten an.
        const dirs = fresh.includes(path) ? path.split('/').slice(0, -1).map((_, i, parts) => `${parts.slice(0, i + 1).join('/')}/`) : [];
        openMenu(e.clientX, e.clientY, [
          { label: tr('git.fileHistory'), disabled: off, run: () => openFile(list, path, 'diff') },
          { label: tr('git.blame'), disabled: off, run: () => openFile(list, path, 'blame') },
          ...(fresh.length ? ['-', { label: tr('git.ignore'), run: () => act({ op: 'ignore', paths: fresh }) }] : []),
          ...dirs.map((dir) => ({ label: tr('git.ignoreDir', dir), run: () => act({ op: 'ignore', paths: [dir] }) })),
        ]);
      });
    }

    const body = h('div', { class: 'git-body' }, sideBox, sideGrip, history, commitBox, fileBox, empty);
    const el = h('div', { class: 'git' }, toolbar, opBar, note, body);
    el.addEventListener('keydown', (e) => {
      if (e.key === 'F5') { e.preventDefault(); e.stopPropagation(); reload(); }
      else if (!committing && !file && repo && mod(e) && !e.shiftKey && e.key.toLowerCase() === 'f') { e.preventDefault(); e.stopPropagation(); search.focus(); search.select(); }
      else if (committing && !file && mod(e) && e.key === 'Enter') { e.preventDefault(); if (!commitBtn.disabled) commit(false); }
    });

    // ---------- Laden ----------
    async function reload() {
      const mine = ++token;
      try {
        const data = await api.git.load(repo?.root || dir);
        if (mine !== token) return;
        repo = data; error = '';
      } catch (e) {
        if (mine !== token) return;
        repo = null; error = e.message;
      }
      draw();
    }

    async function act(action, doing) {
      if (busy || !repo) return false;
      busy = doing || tr('git.running'); drawToolbar(); drawOperation(); commitState();
      let ok = true;
      try { await api.git.act(repo.root, action); } catch (e) { ok = false; showError(tr('git.failed'), e); }
      await reload();
      busy = ''; drawToolbar(); drawOperation(); commitState(); drawLines();
      if (repo) drawSide();
      return ok;
    }

    // ---------- Aktionen ----------
    const changes = (picked, list) => list.filter((f) => picked.includes(f.path)).flatMap((f) => (f.from ? [f.from, f.path] : [f.path]));
    function stage(paths) { if (paths.length) act({ op: 'stage', paths }); }
    function unstage(picked) { const paths = changes(picked, stagedOf(repo.status)); if (paths.length) act({ op: 'unstage', paths }); }
    async function commit(push) {
      if (!(await act({ op: 'commit', message: message.value, amend: amend.checked }))) return;
      message.value = ''; amend.checked = false;
      if (push) await act({ op: 'push' }, `${tr('git.push')} …`);
      if (repo && !repo.status.length) committing = false;
      selected = null; draw();
    }
    async function push() {
      const ok = await ask({ title: tr('git.pushAsk', repo.branch), body: repo.upstream || tr('git.pushNew'), buttons: [{ label: tr('git.push'), value: 'ok', kind: 'primary' }] });
      if (ok === 'ok') act({ op: 'push' }, `${tr('git.push')} …`);
    }
    async function newBranch(at, label) {
      const name = await ask({ title: tr('git.newBranchAt', label), input: '', buttons: [{ label: tr('files.create'), value: 'ok', kind: 'primary' }] });
      if (name?.trim()) act({ op: 'branch', name: name.trim(), at });
    }
    async function confirmed(title, label, action, kind = 'danger', body = []) {
      if (await ask({ title, body, buttons: [{ label, value: 'ok', kind }] }) === 'ok') act(action);
    }
    // Löscht auch nicht zusammengeführte Zweige; deshalb warnt der Dialog.
    function deleteBranches(title, names, body = []) {
      confirmed(title, tr('files.delete'), { op: 'delete_branch', names }, 'danger', [tr('git.deleteWarn'), ...body]);
    }
    const otherBranches = () => repo.refs.filter((r) => r.kind === 'head' && r.name !== repo.branch).map((r) => r.name);
    function deleteAll() {
      const names = otherBranches();
      deleteBranches(tr('git.deleteAllAsk', names.length), names, [h('ul', {}, names.map((name) => h('li', {}, name)))]);
    }
    // Merge und Rebase des aktuellen Zweigs mit `name`, das auf den Commit `hash` zeigt.
    function integrateItems(name, label, hash) {
      const current = repo.branch || 'HEAD';
      const disabled = Boolean(repo.operation) || !repo.head || hash === repo.head;
      return [
        { label: tr('git.merge', label, current), disabled, run: () => confirmed(tr('git.mergeAsk', label, current), 'Merge', { op: 'merge', name }, 'primary') },
        { label: tr('git.rebase', current, label), disabled, run: () => confirmed(tr('git.rebaseAsk', current, label), 'Rebase', { op: 'rebase', onto: name }, 'primary') },
      ];
    }
    async function reset(hash, label) {
      const current = repo.branch || 'HEAD';
      // Der Dialog fokussiert den letzten Knopf: Enter darf nicht „Hard“ auslösen.
      const mode = await ask({ title: tr('git.resetAsk', current, label), body: ['git.resetSoft', 'git.resetMixed', 'git.resetHard'].map((key) => tr(key)),
        buttons: [{ label: 'Hard', value: 'hard', kind: 'danger' }, { label: 'Soft', value: 'soft' }, { label: 'Mixed', value: 'mixed', kind: 'primary' }] });
      if (mode) act({ op: 'reset', hash, mode });
    }
    const refName = (ref) => (ref.kind === 'tag' ? `refs/tags/${ref.name}` : ref.name);
    // Zum Zweig einer Gegenstelle gehört ein lokaler gleichen Namens; fehlt er, wird er angelegt.
    function checkoutRemote(name) {
      const remote = repo.remotes.find((r) => name.startsWith(`${r}/`));
      const local = remote ? name.slice(remote.length + 1) : name;
      act(repo.refs.some((r) => r.kind === 'head' && r.name === local) ? { op: 'checkout', name: local } : { op: 'track', name });
    }
    const checkoutRef = (ref) => (ref.kind === 'remote' ? checkoutRemote(ref.name) : act({ op: 'checkout', name: refName(ref) }));

    function refItems(ref) {
      return [
        { label: tr('git.checkout', ref.name), disabled: ref.kind === 'head' && ref.name === repo.branch, run: () => checkoutRef(ref) },
        { label: tr('git.newBranch'), run: () => newBranch(ref.hash, ref.name) },
        ...integrateItems(refName(ref), ref.name, ref.hash),
        ...(ref.kind === 'head' ? [{ label: tr('git.deleteBranch'), disabled: ref.name === repo.branch, run: () => deleteBranches(tr('git.deleteAsk', ref.name), [ref.name]) }] : []),
        { label: tr('git.copyName'), run: () => api.copyText(ref.name) },
      ];
    }
    revs.el.addEventListener('contextmenu', (e) => {
      e.preventDefault();
      const key = e.target.closest('[data-key]')?.dataset.key;
      if (!key || key === 'work' || key === 'index') return;
      revs.select(key);
      const short = key.slice(0, 8);
      // Mit Zweignamen statt Commit-ID bekommt der Merge die gewohnte Nachricht.
      const ref = repo.refs.find((r) => r.hash === key && !(r.kind === 'head' && r.name === repo.branch));
      openMenu(e.clientX, e.clientY, [
        ...repo.refs.filter((r) => r.hash === key).map((r) => ({ label: tr('git.checkout', r.name), disabled: r.kind === 'head' && r.name === repo.branch, run: () => checkoutRef(r) })),
        { label: tr('git.checkout', short), run: () => act({ op: 'checkout', name: key }) },
        { label: tr('git.newBranch'), run: () => newBranch(key, short) }, '-',
        ...integrateItems(ref ? refName(ref) : key, ref ? ref.name : short, key),
        { label: tr('git.cherryPick', short), disabled: Boolean(repo.operation) || !repo.head || key === repo.head, run: () => confirmed(tr('git.cherryPickAsk', short, repo.branch || 'HEAD'), 'Cherry-Pick', { op: 'cherry_pick', hash: key }, 'primary') },
        { label: tr('git.revert', short), disabled: Boolean(repo.operation) || !repo.head, run: () => confirmed(tr('git.revertAsk', short, repo.branch || 'HEAD'), 'Revert', { op: 'revert', hash: key }, 'primary') },
        { label: tr('git.reset', repo.branch || 'HEAD'), disabled: Boolean(repo.operation) || !repo.head, run: () => reset(key, short) }, '-',
        { label: tr('git.copyHash'), run: () => api.copyText(key) },
      ]);
    });

    // ---------- Anzeigen ----------
    function drawToolbar() {
      const off = !repo || Boolean(busy);
      const count = repo?.status.length || 0;
      const sideBtn = button('side', 'git.sidebar', () => { side = !side; draw(); });
      sideBtn.setAttribute('aria-pressed', String(side));
      sideBtn.disabled = committing || Boolean(file);
      const commitTool = committing
        ? button('back', 'git.history', () => { committing = false; file = null; draw(); }, tr('git.history'))
        : button('commit', 'git.commit', () => { committing = true; file = null; draw(); unstaged.el.focus(); }, `${tr('git.commit')} (${count})`);
      const pull = button('pull', 'git.pull', () => act({ op: 'pull' }, `${tr('git.pull')} …`), repo?.behind ? String(repo.behind) : '');
      const pushTool = button('push', 'git.push', push, repo?.ahead ? String(repo.ahead) : '');
      const fetch = button('fetch', 'git.fetch', () => act({ op: 'fetch' }, `${tr('git.fetch')} …`));
      const stash = button('stash', 'git.stash', () => act({ op: 'stash' }));
      commitTool.disabled = off; pull.disabled = off || !repo.upstream; pushTool.disabled = off || !repo.branch || !repo.remotes.length || !repo.head;
      fetch.disabled = off || !repo.remotes.length; stash.disabled = off || !count || !repo.head;
      branchName.textContent = repo ? repo.branch || `${tr('git.detached')} ${repo.head.slice(0, 8)}` : '';
      branchName.title = repo ? repo.root : dir;
      toolbar.replaceChildren(sideBtn, button('reload', 'git.refresh', reload), branchName, commitTool, pull, pushTool, fetch, stash);
      note.textContent = busy || (repo?.truncated && !committing ? tr('git.truncated', repo.commits.length) : '');
      note.hidden = !note.textContent;
    }

    // Leiste für einen offenen Merge, Rebase, Cherry-Pick oder Revert.
    function drawOperation() {
      const op = repo?.operation;
      opBar.hidden = !op;
      if (!op) { opBar.replaceChildren(); return; }
      const conflicts = repo.status.filter(conflicted).length;
      const action = (key, run, off) => { const b = h('button', { onclick: run }, tr(key)); b.disabled = Boolean(busy) || off; return b; };
      const name = { merge: 'Merge', rebase: 'Rebase', 'cherry-pick': 'Cherry-Pick', revert: 'Revert' }[op];
      opBar.replaceChildren(
        h('span', {}, conflicts ? tr('git.opConflicts', name, conflicts) : tr('git.opReady', name)),
        action('git.continue', () => act({ op: 'continue' }), conflicts > 0),
        ...(op === 'merge' ? [] : [action('git.skip', () => confirmed(tr('git.skipAsk'), tr('git.skip'), { op: 'skip' }), false)]),
        action('git.abort', () => confirmed(tr('git.abortAsk', name), tr('git.abort'), { op: 'abort' }), false));
    }

    function drawSide() {
      const section = (id, items, tool) => {
        const head = h('button', { class: 'git-section', 'aria-expanded': String(!closed.has(id)), onclick: () => { if (!closed.delete(id)) closed.add(id); drawSide(); } }, `${closed.has(id) ? '▸' : '▾'} ${tr(`git.${id}`)} (${items.length})`);
        return [tool ? h('div', { class: 'git-section-row' }, head, tool) : head, ...(closed.has(id) ? [] : items)];
      };
      const clear = iconBtn('trash', 'git.deleteAll', deleteAll, 'ib');
      clear.disabled = Boolean(busy) || !otherBranches().length;
      const item = (label, title, current, pick, run, menu) => h('button', {
        class: `git-ref${current ? ' current' : ''}`, title, onclick: pick, ondblclick: run,
        oncontextmenu: (e) => { e.preventDefault(); openMenu(e.clientX, e.clientY, menu()); },
      }, label);
      const refs = (kind) => repo.refs.filter((r) => r.kind === kind).map((r) => item(r.name, r.name, kind === 'head' && r.name === repo.branch, () => jump(r.hash), () => checkoutRef(r), () => refItems(r)));
      const scroll = sideBox.scrollTop;
      sideBox.replaceChildren(...[
        ...section('branches', refs('head'), clear), ...section('remotes', refs('remote')), ...section('tags', refs('tag')),
        ...section('stashes', repo.stashes.map((s) => item(s.subject, `${s.name}: ${s.subject}`, false,
          () => { committing = false; file = null; draw(); revs.clear(); showRevision(s.hash); }, () => act({ op: 'stash_apply', name: s.name }), () => [
            { label: tr('git.apply'), run: () => act({ op: 'stash_apply', name: s.name }) },
            { label: tr('git.pop'), run: () => act({ op: 'stash_pop', name: s.name }) },
            { label: tr('git.drop'), run: () => confirmed(tr('git.dropAsk', s.subject), tr('git.drop'), { op: 'stash_drop', name: s.name }) },
          ]))),
      ]);
      sideBox.scrollTop = scroll;
    }

    function jump(hash) {
      if (!revs.keys.includes(hash)) { toast(tr('git.notListed')); return; }
      if (committing || file) { committing = false; file = null; draw(); }
      revs.select(hash); revs.reveal(hash);
    }

    function drawRevisions() {
      const work = unstagedOf(repo.status); const index = stagedOf(repo.status);
      const artificial = [];
      if (work.length) artificial.push({ hash: 'work', parents: index.length ? ['index'] : [repo.head].filter(Boolean), subject: `${tr('git.workdir')} (${work.length})` });
      if (index.length) artificial.push({ hash: 'index', parents: [repo.head].filter(Boolean), subject: `${tr('git.index')} (${index.length})` });
      const all = [...artificial, ...repo.commits];
      const rows = layout(all);
      const width = Math.min(10, rows.reduce((n, r) => Math.max(n, r.width), 1));
      const scroll = revs.el.scrollTop;
      revs.fill(all.map((c, i) => {
        const fake = i < artificial.length;
        const marks = repo.refs.filter((r) => r.hash === c.hash).map((r) => h('span', { class: `git-mark ${r.kind}${r.kind === 'head' && r.name === repo.branch ? ' current' : ''}` }, r.name));
        if (c.hash === repo.head && !repo.branch) marks.unshift(h('span', { class: 'git-mark head current' }, 'HEAD'));
        return h('div', { class: `git-rev${fake ? ' artificial' : ''}${c.hash === repo.head ? ' at-head' : ''}`, role: 'option', 'data-key': c.hash, title: c.subject },
          graph(rows[i], width, fake), h('span', { class: 'subject' }, marks, c.subject),
          h('span', { class: 'author' }, c.author || ''), h('span', { class: 'date' }, fake ? '' : date(c.time)), h('span', { class: 'id' }, fake ? '' : c.hash.slice(0, 8)));
      }));
      revs.el.scrollTop = scroll;
      markHits();
    }

    // ---------- Suche ----------
    // Sucht in den geladenen Revisionen; der Graph bleibt vollständig, Treffer werden nur markiert.
    function markHits() {
      const q = search.value.trim().toLowerCase();
      const matches = (c) => [c.subject, c.author, ...repo.refs.filter((r) => r.hash === c.hash).map((r) => r.name)].some((t) => t.toLowerCase().includes(q))
        // Kürzere Eingaben träfen zufällig viele Commit-IDs.
        || (q.length >= 4 && c.hash.startsWith(q));
      hits = new Set(q ? repo.commits.filter(matches).map((c) => c.hash) : []);
      for (const row of revs.el.children) row.classList.toggle('hit', hits.has(row.dataset.key));
      drawCount();
    }
    function drawCount() {
      const at = [...hits].indexOf(revs.cur) + 1;
      count.textContent = search.value.trim() ? `${at || '–'}/${hits.size}` : '';
      prevHit.disabled = nextHit.disabled = !hits.size;
    }
    function goTo(key) { revs.select(key); revs.reveal(key); }
    // Beim Tippen bleibt die Auswahl stehen, solange sie passt.
    function find() {
      markHits();
      if (!hits.size) return;
      if (hits.has(revs.cur)) revs.reveal(revs.cur); else goTo([...hits][0]);
    }
    // Nächster oder vorheriger Treffer ab der Auswahl, am Ende wieder von vorn.
    function step(direction) {
      const from = revs.keys.indexOf(revs.cur);
      const list = direction > 0 ? [...hits] : [...hits].reverse();
      const next = list.find((hash) => (revs.keys.indexOf(hash) - from) * direction > 0) ?? list[0];
      if (next) goTo(next);
    }

    async function showRevision(key) {
      const mine = ++detailToken;
      selected = key; details = null;
      if (key === 'work' || key === 'index') {
        files = key === 'work' ? unstagedOf(repo.status) : stagedOf(repo.status);
      } else {
        try {
          const d = await api.git.details(repo.root, key);
          if (mine !== detailToken) return;
          details = d; files = d.files.map((f) => ({ path: f.path, from: f.from, code: f.index }));
        } catch (e) { if (mine !== detailToken) return; files = []; showError(tr('git.failed'), e); }
      }
      changed.fill(files.map(fileRow));
      if (!changed.cur && files.length) changed.select(files[0].path); else showDiff();
      drawDetails();
    }

    function drawDetails() {
      tabs.replaceChildren(...['commit', 'diff'].map((id) => h('button', { role: 'tab', 'aria-selected': String(tab === id), onclick: () => { tab = id; drawDetails(); } },
        id === 'commit' ? tr('git.tabCommit') : `${tr('git.tabDiff')} (${files.length})`)));
      info.hidden = tab !== 'commit'; changed.el.hidden = tab !== 'diff'; diff.hidden = tab !== 'diff';
      const d = details;
      const line = (key, value) => [h('dt', {}, tr(key)), h('dd', {}, value)];
      info.replaceChildren(...(d ? [
        h('dl', {},
          line('git.author', `${d.author} <${d.email}>`), line('git.date', date(d.time)),
          d.committer !== d.author ? line('git.committer', `${d.committer}, ${date(d.commit_time)}`) : [],
          line('git.id', d.hash),
          d.parents.length ? line('git.parents', d.parents.map((p) => h('button', { class: 'git-link', onclick: () => jump(p) }, p.slice(0, 8)))) : []),
        h('pre', {}, d.message),
      ] : []));
    }

    // target beschreibt, welche Änderung gemeint ist (siehe git::Target).
    async function loadDiff(box, target) {
      const mine = ++diffToken;
      if (box === commitDiff) { lineDiff = null; drawLines(); }
      if (!target) { box.replaceChildren(); return; }
      let text;
      try { text = await api.git.diff(repo.root, target); } catch (e) { text = tr(e.message); }
      if (mine !== diffToken) return;
      // Nach dem Vormerken einzelner Zeilen soll derselbe Diff nicht nach oben springen.
      const key = JSON.stringify(target); const top = (box === commitDiff || target.kind === 'head') && box.dataset.key === key ? box.scrollTop : 0;
      box.replaceChildren(...(text ? diffView(text) : [h('div', { class: 'meta' }, tr('git.noDiff'))]));
      box.dataset.key = key; box.scrollTop = top;
      // Kombinierte Diffs bei Konflikten („@@@“) lassen sich nicht zeilenweise vormerken.
      if (box === commitDiff && /^@@ /m.test(text)) { lineDiff = { target, text, picked: new Set(), last: null }; drawLines(); }
    }

    function drawLines() {
      lineBar.hidden = !lineDiff;
      commitDiff.classList.toggle('pickable', Boolean(lineDiff));
      if (!lineDiff) return;
      const { target, picked } = lineDiff;
      [...commitDiff.children].forEach((row, i) => row.classList.toggle('picked', picked.has(i)));
      lineBtn.textContent = tr(target.kind === 'work' ? 'git.stageLines' : 'git.unstageLines', picked.size);
      lineBtn.disabled = Boolean(busy) || !picked.size;
      // Verwerfen ändert die Datei selbst und gibt es deshalb nur im Arbeitsverzeichnis.
      discardBtn.hidden = target.kind !== 'work';
      discardBtn.textContent = tr('git.discardLines', picked.size);
      discardBtn.disabled = lineBtn.disabled;
      lineHint.textContent = tr('git.linesHint');
    }
    // Klick wählt eine geänderte Zeile an oder ab, Umschalt-Klick den Bereich seit dem letzten Klick.
    function pickLine(e) {
      const row = e.target.closest('.add, .del');
      if (!lineDiff || !row || !window.getSelection().isCollapsed) return;
      const rows = [...commitDiff.children];
      const i = rows.indexOf(row);
      const { picked, last } = lineDiff;
      const from = e.shiftKey && last !== null ? last : i;
      const range = rows.map((r, n) => n).filter((n) => n >= Math.min(from, i) && n <= Math.max(from, i) && rows[n].matches('.add, .del'));
      const off = !e.shiftKey && picked.has(i);
      lineDiff = { ...lineDiff, last: i, picked: new Set(off ? [...picked].filter((n) => n !== i) : [...picked, ...range]) };
      drawLines();
    }
    function applyLines() {
      if (!lineDiff?.picked.size) return;
      const { target, text, picked } = lineDiff;
      act({ op: 'lines', target, lines: [...picked], shown: text });
    }
    function discardLines() {
      if (!lineDiff?.picked.size) return;
      const { target, text, picked } = lineDiff;
      confirmed(tr('git.discardLinesAsk', picked.size, target.path), tr('preview.discard'), { op: 'discard_lines', target, lines: [...picked], shown: text });
    }
    const targetOf = (kind, f) => (kind === 'work' ? { kind, path: f.path, untracked: f.code === '?' } : { kind, path: f.path, from: f.from });
    function showDiff() {
      const f = files.find((x) => x.path === changed.cur);
      if (!f) return loadDiff(diff, null);
      return loadDiff(diff, selected === 'work' || selected === 'index' ? targetOf(selected, f) : { kind: 'commit', hash: selected, path: f.path, from: f.from });
    }

    function pickChange(list, otherList) { otherList.clear(); showChange(list); }
    function showChange(list) {
      const work = list === unstaged;
      const f = (work ? unstagedOf : stagedOf)(repo.status).find((x) => x.path === list.cur);
      loadDiff(commitDiff, f && targetOf(work ? 'work' : 'index', f));
    }

    function commitState() {
      const ready = repo && !busy && message.value.trim() && (stagedOf(repo.status).length || amend.checked);
      commitBtn.disabled = !ready;
      pushBtn.disabled = !ready || !repo.branch || !repo.remotes.length || amend.checked;
    }

    function drawCommit() {
      const work = unstagedOf(repo.status); const index = stagedOf(repo.status);
      const head = (key, list, icon, one, onOne, all, onAll) => {
        const a = button(icon, one, onOne, tr(one)); const b = button(icon, all, onAll, tr(all));
        a.disabled = b.disabled = !list.length;
        return [h('strong', {}, `${tr(key)} (${list.length})`), a, b];
      };
      unstaged.fill(work.map(fileRow)); staged.fill(index.map(fileRow));
      unstagedHead.replaceChildren(...head('git.unstaged', work, 'pull', 'git.stage', () => stage([...unstaged.sel]), 'git.stageAll', () => stage(work.map((f) => f.path))));
      stagedHead.replaceChildren(...head('git.staged', index, 'push', 'git.unstage', () => unstage([...staged.sel]), 'git.unstageAll', () => unstage(index.map((f) => f.path))));
      amend.disabled = !repo.head; amendLabel.textContent = tr('git.amend');
      commitBtn.textContent = tr('git.commit'); pushBtn.textContent = tr('git.commitPush');
      message.placeholder = tr('git.message');
      commitState();
      const list = staged.cur ? staged : unstaged;
      if (!list.cur && list.keys.length) list.select(list.keys[0]); else showChange(list);
    }

    function draw() {
      if (repo && file && !revisionsOf(file).length) file = null;
      translate(el);
      applySide();
      drawToolbar();
      drawOperation();
      empty.hidden = Boolean(repo); empty.textContent = error ? tr(error) : tr('preview.loading');
      sideBox.hidden = !repo || !side || committing || Boolean(file); history.hidden = !repo || committing || Boolean(file);
      sideGrip.hidden = sideBox.hidden;
      commitBox.hidden = !repo || !committing || Boolean(file); fileBox.hidden = !repo || !file;
      if (!repo) return;
      drawSide();
      if (file) { drawFile(); showFile(); return; }
      if (committing) { drawCommit(); return; }
      drawRevisions();
      // Arbeitsverzeichnis und Index ändern sich; verschwundene Zeilen weichen dem HEAD.
      const key = selected && (revs.keys.includes(selected) || repo.stashes.some((s) => s.hash === selected)) ? selected : revs.keys.includes('work') ? 'work' : revs.keys.includes('index') ? 'index' : repo.head;
      if (!key) { selected = null; details = null; files = []; changed.fill([]); drawDetails(); loadDiff(diff, null); return; }
      if (revs.keys.includes(key)) { revs.sel = new Set(); revs.select(key); } else showRevision(key);
    }

    const view = {
      kind: 'git',
      attach(parent) {
        if (el.parentNode === parent) return;
        parent.replaceChildren(el);
        if (!attached) { attached = true; draw(); }
        reload();
      },
      focus: () => (repo ? (file ? fileRevs.el : committing ? unstaged.el : revs.el) : el.querySelector('button'))?.focus(),
      dispose() { token++; views.delete(view); el.remove(); },
      redraw() { if (attached) draw(); },
      // Nach dem Wechsel aus einem anderen Programm kann sich alles geändert haben.
      wake() { if (el.offsetParent && !busy) reload(); },
    };
    views.add(view);
    return view;
  }

  document.addEventListener('lang', () => views.forEach((v) => v.redraw()));
  window.addEventListener('focus', () => views.forEach((v) => v.wake()));
  window.gitView = { create };
})();
