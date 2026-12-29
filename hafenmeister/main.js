'use strict';
const { app, BrowserWindow, ipcMain, shell, clipboard, nativeTheme, Menu } = require('electron');
const path = require('node:path');
const fs = require('node:fs');
const netTools = require('./lib/net');
const files = require('./lib/files');

let win;
const stateFile = () => path.join(app.getPath('userData'), 'zustand.json');
const jobs = new Map();
const watchers = new Map();

netTools.setOwnPids(() => [process.pid, ...app.getAppMetrics().map((m) => m.pid)]);

const overlay = () => (nativeTheme.shouldUseDarkColors
  ? { color: '#0E1A2B', symbolColor: '#DCE8F2', height: 44 } : { color: '#D3E7F3', symbolColor: '#16294A', height: 44 });

function createWindow() {
  win = new BrowserWindow({
    width: 1320, height: 840, minWidth: 940, minHeight: 560, show: false,
    title: 'Hafenmeister', icon: path.join(__dirname, 'ui', 'icon.png'),
    backgroundColor: nativeTheme.shouldUseDarkColors ? '#0E1A2B' : '#FFFFFF',
    titleBarStyle: 'hidden', titleBarOverlay: overlay(),
    webPreferences: { preload: path.join(__dirname, 'preload.js'), contextIsolation: true, sandbox: true, nodeIntegration: false },
  });
  win.webContents.setWindowOpenHandler(() => ({ action: 'deny' }));
  win.webContents.on('will-navigate', (e) => e.preventDefault());
  win.once('ready-to-show', () => win.show());
  win.loadFile(path.join(__dirname, 'ui', 'index.html'));
}
nativeTheme.on('updated', () => { if (process.platform !== 'darwin') win?.setTitleBarOverlay(overlay()); });

const send = (ch, data) => { if (win && !win.isDestroyed()) win.webContents.send(ch, data); };

// Fehler als Daten zurückgeben, damit die Oberfläche den reinen Text zeigen kann
function handle(name, fn) {
  ipcMain.handle(name, async (_e, ...args) => {
    try { return { ok: true, value: await fn(...args) }; } catch (e) { return { ok: false, error: e.message || String(e) }; }
  });
}
async function asJob(id, fn) {
  const ctl = new AbortController();
  jobs.set(id, ctl);
  try { return await fn(ctl.signal); } finally { jobs.delete(id); }
}

handle('ports:list', () => netTools.listPorts());
handle('ports:end', (req) => netTools.endProcess(req));
handle('ports:scan', (id, req) => asJob(id, (signal) => netTools.scan(req, (u) => send('scan', { id, ...u }), signal)));
handle('job:cancel', (id) => { jobs.get(id)?.abort(); });

handle('files:list', (p) => files.list(p));
handle('files:places', async () => {
  const known = [['home', 'Benutzerordner'], ['desktop', 'Desktop'], ['documents', 'Dokumente'], ['downloads', 'Downloads']];
  const folders = known.map(([k, name]) => { try { return { name, path: app.getPath(k) }; } catch { return null; } })
    .filter((f) => f && fs.existsSync(f.path));
  return { folders, drives: await files.drives() };
});
handle('files:mkdir', (dir, name) => files.mkdir(dir, name));
handle('files:rename', (src, name) => files.rename(src, name));
handle('files:conflicts', (sources, dest) => files.conflicts(sources, dest));
handle('files:transfer', (id, req) => asJob(id, (signal) => files.transfer(req, (u) => send('transfer', { id, ...u }), signal)));
handle('files:trash', async (paths) => {
  const errors = [];
  for (const p of paths) { try { await shell.trashItem(path.resolve(p)); } catch { errors.push(path.basename(p)); } }
  return errors;
});
handle('files:open', async (p) => { const err = await shell.openPath(p); if (err) throw new Error(err); });
handle('files:reveal', (p) => shell.showItemInFolder(p));
handle('files:watch', (pane, dir) => {
  watchers.get(pane)?.close();
  watchers.delete(pane);
  try {
    let t;
    const w = fs.watch(dir, () => { clearTimeout(t); t = setTimeout(() => send('changed', { pane, dir }), 250); });
    w.on('error', () => { w.close(); send('changed', { pane, dir }); });
    watchers.set(pane, w);
  } catch { /* z. B. Netzlaufwerk ohne Benachrichtigungen; F5-Laden über den Knopf bleibt möglich */ }
});
handle('clipboard:write', (t) => clipboard.writeText(String(t)));

handle('state:load', () => { try { return JSON.parse(fs.readFileSync(stateFile(), 'utf8')); } catch { return null; } });
handle('state:save', (s) => fs.writeFileSync(stateFile(), JSON.stringify(s)));

if (!app.requestSingleInstanceLock()) app.quit();
else {
  app.on('second-instance', () => { if (win) { if (win.isMinimized()) win.restore(); win.focus(); } });
  app.whenReady().then(() => {
    // Ohne eigenes Menü blieben unter macOS Kopieren/Einfügen in Textfeldern tot; sonst stört es (Strg+W schließt Tabs).
    Menu.setApplicationMenu(process.platform === 'darwin'
      ? Menu.buildFromTemplate([{ role: 'appMenu' }, { role: 'editMenu' }]) : null);
    createWindow();
  });
  app.on('window-all-closed', () => app.quit());
}
