'use strict';
// Stellt window.api in derselben Form bereit wie früher preload.js.
(() => {
  const { invoke } = window.__TAURI__.core;
  const { listen } = window.__TAURI__.event;
  const platform = /Mac/.test(navigator.platform) ? 'darwin' : /Win/.test(navigator.platform) ? 'win32' : 'linux';
  const call = async (cmd, args) => {
    try { return await invoke(cmd, args); } catch (e) { throw new Error(String(e)); }
  };
  const on = (ch) => (fn) => listen(ch, (e) => fn(e.payload));

  window.api = {
    platform,
    ports: {
      list: () => call('ports_list'),
      end: (req) => call('ports_end', { req }),
      scan: (id, req) => call('ports_scan', { id, req }),
      onScan: on('scan'),
    },
    files: {
      list: (path) => call('files_list', { path }),
      search: (id, path, query, regex, content, hidden) => call('files_search', { id, path, query, regex, content, hidden }),
      places: () => call('files_places'),
      mkdir: (dir, name) => call('files_mkdir', { dir, name }),
      mkfile: (dir, name) => call('files_mkfile', { dir, name }),
      rename: (src, name) => call('files_rename', { src, name }),
      conflicts: (sources, dest) => call('files_conflicts', { sources, dest }),
      transfer: (id, req) => call('files_transfer', { id, req }),
      zip: (id, sources, dest) => call('files_zip', { id, sources, dest }),
      unzip: (id, sources, dest) => call('files_unzip', { id, sources, dest }),
      trash: (paths) => call('files_trash', { paths }),
      open: (path) => call('files_open', { path }),
      dragOut: (paths, moving) => call('files_drag', { paths, moving }),
      reveal: (path) => call('files_reveal', { path }),
      watch: (pane, dir) => call('files_watch', { pane, dir }),
      onTransfer: on('transfer'),
      onSearch: on('search'),
      onChanged: on('changed'),
      pathOf: (path) => path, // dnd.js liefert für Dateien von außen schon Pfade
    },
    term: {
      open: (id, dir, cols, rows) => call('term_open', { id, dir, cols, rows }),
      write: (id, data) => call('term_write', { id, data }),
      resize: (id, cols, rows) => call('term_resize', { id, cols, rows }),
      close: (id) => call('term_close', { id }),
      onData: on('term'),
      onExit: on('term-exit'),
    },
    git: {
      load: (dir) => call('git_load', { dir }),
      details: (root, hash) => call('git_details', { root, hash }),
      diff: (root, target) => call('git_diff', { root, target }),
      history: (root, hash, path) => call('git_history', { root, hash, path }),
      blame: (root, hash, path) => call('git_blame', { root, hash, path }),
      act: (root, action) => call('git_act', { root, action }),
    },
    http: {
      send: (req) => call('api_send', { req }),
      import: (source) => call('api_import', { source }),
    },
    postgres: {
      run: (id, target, sql, write) => call('postgres_run', { id, target, sql, write }),
      script: (id, target, sql, index, kind, first, rows) => call('postgres_script', { id, target, sql, index, kind, first, rows }),
      export: (id, target, sql) => call('postgres_export', { id, target, sql }),
      structure: (id, target) => call('postgres_structure', { id, target }),
    },
    browser: {
      show: (id, address, area) => call('browser_show', { id, address, area }),
      hide: () => call('browser_hide'),
      close: (id) => call('browser_close', { id }),
      step: (id, step) => call('browser_step', { id, step }),
      url: (id) => call('browser_url', { id }),
      onTitle: on('browser-title'),
      onOpen: on('browser-open'),
    },
    preview: {
      allow: (path) => call('preview_allow', { path }),
      page: (path, html) => call('preview_page', { path, html }),
      pageUrl: (name) => window.__TAURI__.core.convertFileSrc(name, 'preview'),
      url: (path) => window.__TAURI__.core.convertFileSrc(path),
      read: (path, force = false) => call('preview_read', { path, force }),
      write: (path, text, crlf, expected) => call('preview_write', { path, text, crlf, expected }),
      markdown: (text) => call('preview_markdown', { text }),
      docx: (path, force = false) => call('preview_docx', { path, force }),
      docxOpen: (path, force = false) => call('preview_docx_open', { path, force }),
      docxSave: (path, blocks, expected, force = false) => call('preview_docx_save', { path, blocks, expected, force }),
      xlsxOpen: (path, force = false) => call('preview_xlsx_open', { path, force }),
      xlsxSave: (path, changes, expected, force = false) => call('preview_xlsx_save', { path, changes, expected, force }),
      pptxOpen: (path, force = false) => call('preview_pptx_open', { path, force }),
      pptxSave: (path, changes, expected, force = false) => call('preview_pptx_save', { path, changes, expected, force }),
      sqliteSchema: (path) => call('preview_sqlite_schema', { path }),
      sqliteQuery: (id, path, sql, write) => call('preview_sqlite_query', { id, path, sql, write }),
      sqliteScript: (id, path, sql, kind, first, rows) => call('preview_sqlite_script', { id, path, sql, kind, first, rows }),
      sqliteExport: (id, path, sql) => call('preview_sqlite_export', { id, path, sql }),
      // Bilder gehen roh über die Brücke: davor der Änderungszeitpunkt bzw. die Angaben zum Ziel.
      readImage: async (path, force = false) => {
        const data = await call('preview_read_image', { path, force });
        return { mtime: new DataView(data).getFloat64(0, true), bytes: new Uint8Array(data, 8) };
      },
      writeImage: (path, bytes, expected, force = false) => {
        const head = new TextEncoder().encode(JSON.stringify({ path, expected, force }));
        const body = new Uint8Array(4 + head.length + bytes.length);
        new DataView(body.buffer).setUint32(0, head.length, true);
        body.set(head, 4);
        body.set(bytes, 4 + head.length);
        return call('preview_write_image', body);
      },
    },
    // fn liefert false, wenn das Fenster offen bleiben soll
    onClose: (fn) => window.__TAURI__.window.getCurrentWindow().onCloseRequested(async (e) => { if (!(await fn())) e.preventDefault(); }),
    access: {
      status: () => call('access_status'),
      unlock: (password) => call('access_unlock', { password }),
      save: (items) => call('access_save', { items }),
      lock: () => call('access_lock'),
      set: (current, password) => call('access_set', { current, password }),
      remove: (current) => call('access_remove', { current }),
    },
    cancel: (id) => call('job_cancel', { id }),
    setAppearance: (lang, theme) => call('set_appearance', { lang, theme }),
    copyText: (text) => call('clipboard_write', { text: String(text) }),
    loadState: () => call('state_load'),
    saveState: (state) => call('state_save', { state }),
  };

  document.documentElement.classList.toggle('mac', platform === 'darwin');
  // Kein Browser-Kontextmenü und kein Neuladen der Oberfläche
  document.addEventListener('contextmenu', (e) => { if (!e.target.closest('input, textarea, .cm-content')) e.preventDefault(); });
  document.addEventListener('keydown', (e) => {
    if (e.key === 'F5' || ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'r')) e.preventDefault();
  });
})();
