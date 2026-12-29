'use strict';
const fs = require('node:fs');
const fsp = require('node:fs/promises');
const path = require('node:path');
const os = require('node:os');
const { pipeline } = require('node:stream/promises');
const { Transform } = require('node:stream');

const WIN = process.platform === 'win32';

const MESSAGES = {
  ENOENT: 'nicht gefunden', EACCES: 'kein Zugriff', EPERM: 'kein Zugriff oder in Benutzung', EBUSY: 'wird gerade benutzt',
  ENOSPC: 'zu wenig Speicherplatz am Ziel', EEXIST: 'existiert bereits', ENOTDIR: 'ist kein Ordner', EROFS: 'das Ziel ist schreibgeschützt',
  ENAMETOOLONG: 'der Name ist zu lang', ENOTEMPTY: 'der Ordner ist nicht leer', EMFILE: 'zu viele Dateien geöffnet',
};
const explain = (e) => MESSAGES[e.code] || e.message;
const exists = (p) => fsp.lstat(p).then((s) => s, (e) => { if (e.code === 'ENOENT') return null; throw e; });

// Datei-IDs unter NTFS haben 64 Bit; nur mit BigInt ist der Vergleich exakt.
async function sameFile(a, b) {
  const [x, y] = await Promise.all([a, b].map((p) => fsp.lstat(p, { bigint: true }).catch(() => null)));
  return Boolean(x && y && x.ino && x.ino === y.ino && x.dev === y.dev);
}

async function mapLimit(items, n, fn) {
  const out = new Array(items.length); let i = 0;
  await Promise.all(Array.from({ length: Math.min(n, items.length) }, async () => {
    while (i < items.length) { const k = i++; out[k] = await fn(items[k]); }
  }));
  return out;
}

function crumbs(p) {
  const root = path.parse(p).root;
  const out = [{ name: WIN ? root.replace(/\\$/, '') : root, path: root }];
  let acc = root;
  for (const part of p.slice(root.length).split(path.sep).filter(Boolean)) {
    acc = path.join(acc, part); out.push({ name: part, path: acc });
  }
  return out;
}

function normalize(input) {
  let p = String(input || '').trim().replace(/^"(.*)"$/, '$1');
  if (p === '~' || p.startsWith('~/') || p.startsWith('~\\')) p = path.join(os.homedir(), p.slice(1));
  if (WIN && /^[a-zA-Z]:$/.test(p)) p += '\\';
  if (!path.isAbsolute(p)) throw new Error('Gib einen vollständigen Pfad ein.');
  return path.resolve(p);
}

async function list(input) {
  const dir = normalize(input);
  let names;
  try { names = await fsp.readdir(dir, { withFileTypes: true }); } catch (e) { throw new Error(`„${dir}“ lässt sich nicht öffnen: ${explain(e)}.`); }
  const entries = await mapLimit(names, 64, async (d) => {
    const full = path.join(dir, d.name);
    let isDir = d.isDirectory(); let size = 0; let mtime = 0; let locked = false;
    try { const s = await fsp.stat(full); isDir = s.isDirectory(); size = s.size; mtime = s.mtimeMs; } catch { locked = true; }
    return { name: d.name, path: full, dir: isDir, link: d.isSymbolicLink(), size: isDir ? 0 : size, mtime, locked, hidden: d.name.startsWith('.') };
  });
  let free = null;
  try { const s = await fsp.statfs(dir); free = s.bavail * s.bsize; } catch { /* nicht verfügbar */ }
  const parent = path.dirname(dir);
  return { path: dir, name: path.basename(dir) || dir, parent: parent === dir ? null : parent, crumbs: crumbs(dir), entries, free };
}

async function drives() {
  const quick = (p) => Promise.race([
    fsp.access(p).then(() => true, () => false), new Promise((r) => setTimeout(() => r(false), 1500))]);
  if (WIN) {
    const letters = 'ABCDEFGHIJKLMNOPQRSTUVWXYZ'.split('').map((l) => `${l}:\\`);
    const ok = await Promise.all(letters.map(quick));
    return letters.filter((_, i) => ok[i]).map((p) => ({ name: p, path: p }));
  }
  const out = [{ name: 'Computer', path: '/' }];
  for (const base of ['/Volumes', '/media', `/media/${os.userInfo().username}`, '/mnt']) {
    const kids = await fsp.readdir(base, { withFileTypes: true }).catch(() => []);
    for (const k of kids) if (k.isDirectory()) out.push({ name: k.name, path: path.join(base, k.name) });
  }
  return out;
}

function checkName(name) {
  const n = String(name || '').trim();
  if (!n || n === '.' || n === '..') throw new Error('Gib einen Namen ein.');
  if (/[/\0]/.test(n) || (WIN && /[\\:*?"<>|]/.test(n))) throw new Error('Der Name enthält Zeichen, die nicht erlaubt sind: \\ / : * ? " < > |');
  return n;
}

async function mkdir(dir, name) {
  const p = path.join(dir, checkName(name));
  try { await fsp.mkdir(p); } catch (e) { throw new Error(`„${name}“ wurde nicht angelegt: ${explain(e)}.`); }
  return path.basename(p);
}

async function rename(src, name) {
  const n = checkName(name);
  const dst = path.join(path.dirname(src), n);
  if (dst === src) return n;
  if (await exists(dst)) {
    // Reine Änderung der Groß-/Kleinschreibung: Ziel ist dieselbe Datei
    const same = await sameFile(src, dst) && path.basename(src).toLowerCase() === n.toLowerCase();
    if (!same) throw new Error(`„${n}“ existiert bereits in diesem Ordner.`);
  }
  try { await fsp.rename(src, dst); } catch (e) { throw new Error(`„${path.basename(src)}“ wurde nicht umbenannt: ${explain(e)}.`); }
  return n;
}

async function uniquePath(p) {
  const { dir, name, ext } = path.parse(p);
  const isDir = await fsp.stat(p).then((s) => s.isDirectory(), () => false);
  const [stem, tail] = isDir ? [name + ext, ''] : [name, ext];
  for (let i = 2; ; i++) {
    const c = path.join(dir, `${stem} (${i})${tail}`);
    if (!(await exists(c))) return c;
  }
}

async function conflicts(sources, dest) {
  const out = [];
  const realDest = await fsp.realpath(dest);
  for (const s of sources) {
    if ((await fsp.realpath(path.dirname(s))) === realDest) continue; // gleicher Ordner, wird gesondert behandelt
    if (await exists(path.join(dest, path.basename(s)))) out.push({ name: path.basename(s), dir: (await fsp.lstat(s)).isDirectory() });
  }
  return out;
}

async function measure(p, signal) {
  if (signal.aborted) return 0;
  const s = await fsp.lstat(p).catch(() => null);
  if (!s) return 0;
  if (!s.isDirectory()) return s.isFile() ? s.size : 0;
  let sum = 0;
  for (const n of await fsp.readdir(p).catch(() => [])) sum += await measure(path.join(p, n), signal);
  return sum;
}

/**
 * Kopiert oder verschiebt Einträge nach dest.
 * conflict: 'overwrite' | 'skip' | 'rename'. Ordner gleichen Namens werden zusammengeführt.
 * Beim Verschieben wird eine Quelle erst gelöscht, wenn sie vollständig am Ziel liegt.
 */
async function transfer({ sources, dest, mode, conflict = 'skip' }, onProgress, signal) {
  const st = { done: 0, total: 0, files: 0, skipped: 0, errors: [], current: '' };
  let last = 0;
  const report = (force) => {
    if (force || Date.now() - last > 100) { last = Date.now(); onProgress({ done: st.done, total: st.total, current: st.current }); }
  };
  const fail = (p, e) => { if (!signal.aborted) st.errors.push({ name: path.basename(p), why: explain(e) }); return false; };

  const realDest = await fsp.realpath(dest);
  const destDev = (await fsp.stat(realDest)).dev;

  const jobs = [];
  for (const src of sources) {
    try {
      const s = await fsp.lstat(src);
      if (s.isDirectory()) {
        const rel = path.relative(await fsp.realpath(src), realDest);
        if (rel === '' || (rel !== '..' && !rel.startsWith('..' + path.sep) && !path.isAbsolute(rel))) {
          throw new Error('ein Ordner kann nicht in sich selbst abgelegt werden');
        }
      }
      let dst = path.join(dest, path.basename(src));
      if ((await fsp.realpath(path.dirname(src))) === realDest) {
        if (mode === 'move') { st.skipped++; continue; }
        dst = await uniquePath(dst);
      } else if (conflict === 'rename' && await exists(dst)) dst = await uniquePath(dst);
      jobs.push({ src, dst });
      if (mode === 'copy' || s.dev !== destDev) st.total += await measure(src, signal);
    } catch (e) { fail(src, e); }
  }

  async function copyFile(src, dst, s) {
    // Erst in eine Zwischendatei schreiben: Ein Abbruch beschädigt so keine vorhandene Datei.
    const tmp = path.join(path.dirname(dst), `.${path.basename(dst).slice(0, 180)}.${process.pid}-${Date.now().toString(36)}.teil`);
    let counted = 0;
    try {
      if (s.size > 16 * 1024 * 1024) {
        const count = new Transform({
          highWaterMark: 1024 * 1024,
          transform(chunk, _enc, cb) { counted += chunk.length; st.done += chunk.length; report(); cb(null, chunk); },
        });
        await pipeline(fs.createReadStream(src, { highWaterMark: 1024 * 1024 }), count, fs.createWriteStream(tmp, { flags: 'wx', mode: s.mode }), { signal });
      } else {
        await fsp.copyFile(src, tmp, fs.constants.COPYFILE_EXCL | fs.constants.COPYFILE_FICLONE);
        counted = s.size; st.done += s.size; report();
      }
      await fsp.utimes(tmp, s.atime, s.mtime).catch(() => {});
      signal.throwIfAborted();
      await fsp.rename(tmp, dst);
    } catch (e) {
      st.done -= counted;
      await fsp.rm(tmp, { force: true }).catch(() => {});
      throw e;
    }
  }

  // Liefert true, wenn src vollständig am Ziel angekommen ist.
  async function step(src, dst) {
    if (signal.aborted) return false;
    st.current = path.basename(src); report();
    try {
      const s = await fsp.lstat(src);
      const t = await exists(dst);
      const tDir = t && (t.isDirectory() || (t.isSymbolicLink() && await fsp.stat(dst).then((x) => x.isDirectory(), () => false)));
      if (t && await sameFile(src, dst)) throw new Error('Quelle und Ziel sind dieselbe Datei');

      if (t && !(s.isDirectory() && tDir)) {
        if (s.isDirectory() !== Boolean(tDir)) throw new Error('am Ziel liegt schon ein Eintrag anderer Art mit diesem Namen');
        if (conflict !== 'overwrite') { st.skipped++; if (s.isFile()) st.done += s.size; return false; }
      }
      if (mode === 'move' && (!t || !s.isDirectory())) {
        try { await fsp.rename(src, dst); st.files++; return true; } catch (e) { if (e.code !== 'EXDEV') throw e; }
      }
      if (s.isDirectory()) {
        if (!t) await fsp.mkdir(dst);
        let all = true;
        for (const n of await fsp.readdir(src)) if (!(await step(path.join(src, n), path.join(dst, n)))) all = false;
        if (signal.aborted) return false;
        if (!t) await fsp.utimes(dst, s.atime, s.mtime).catch(() => {});
        if (all && mode === 'move') await fsp.rmdir(src);
        return all;
      }
      if (s.isSymbolicLink()) {
        const link = await fsp.readlink(src);
        if (t) await fsp.unlink(dst);
        await fsp.symlink(link, dst);
      } else if (s.isFile()) await copyFile(src, dst, s);
      else throw new Error('dieser Dateityp lässt sich nicht kopieren');
      if (mode === 'move') await fsp.unlink(src);
      st.files++;
      return true;
    } catch (e) { return fail(src, e); }
  }

  for (const j of jobs) await step(j.src, j.dst);
  report(true);
  return { files: st.files, skipped: st.skipped, errors: st.errors, aborted: signal.aborted };
}

module.exports = { list, drives, mkdir, rename, conflicts, transfer, normalize };
