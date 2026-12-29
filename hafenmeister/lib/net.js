'use strict';
// Ports auflisten, Host scannen, Prozesse beenden. Unterstützt Windows, macOS und Linux.
const { execFile } = require('node:child_process');
const fs = require('node:fs/promises');
const net = require('node:net');
const dns = require('node:dns/promises');
const path = require('node:path');

const WIN = process.platform === 'win32';

function run(cmd, args, opts = {}) {
  return new Promise((resolve, reject) => {
    execFile(cmd, args, { windowsHide: true, maxBuffer: 64 * 1024 * 1024, timeout: 20000, encoding: 'utf8', ...opts },
      (err, stdout, stderr) => {
        if (err && !(opts.tolerant && stdout)) { err.stderr = stderr; reject(err); } else resolve(stdout);
      });
  });
}

function splitAddr(s) {
  const i = s.lastIndexOf(':');
  if (i < 0) return { addr: s, port: 0 };
  const addr = s.slice(0, i).replace(/^\[|\]$/g, '').replace(/%.*$/, '');
  return { addr: addr || '*', port: Number(s.slice(i + 1)) || 0 };
}

// netstat übersetzt den Status (z. B. ABHÖREN). „Lauschend“ wird deshalb an der Gegenstelle mit Port 0 erkannt.
function stateLabel(raw) {
  const s = (raw || '').toUpperCase();
  if (/^(ESTABLISHED|HERGESTELLT)/.test(s)) return 'Verbunden';
  if (/^(TIME_WAIT|WARTEND)/.test(s)) return 'Läuft aus';
  if (/^(CLOSE_WAIT|SCHLIESSEN_WARTEN)/.test(s)) return 'Gegenstelle getrennt';
  if (/^(SYN_SENT|SYN_GESENDET)/.test(s)) return 'Baut auf';
  return raw || '';
}

function parseNetstat(text) {
  const out = [];
  for (const line of text.split(/\r?\n/)) {
    const m = /^\s*(TCP|UDP)\s+(\S+)\s+(\S+)\s+(?:(\S.*?)\s+)?(\d+)\s*$/.exec(line);
    if (!m) continue;
    const l = splitAddr(m[2]);
    const r = splitAddr(m[3]);
    const listening = m[1] === 'UDP' || r.port === 0;
    out.push({
      proto: m[1], addr: l.addr, port: l.port, pid: Number(m[5]), listening,
      remote: listening ? '' : m[3], state: listening ? 'Lauscht' : stateLabel(m[4]),
    });
  }
  return out;
}

function parseLsof(text) {
  const out = [];
  let pid = 0; let cur = null;
  const push = () => {
    if (cur && cur.name) {
      const [local, remote] = cur.name.split('->');
      const l = splitAddr(local);
      if (l.port) {
        const listening = !remote && (cur.proto === 'UDP' || cur.state === 'LISTEN');
        if (listening || remote) {
          out.push({
            proto: cur.proto, addr: l.addr, port: l.port, pid, listening,
            remote: remote || '', state: listening ? 'Lauscht' : stateLabel(cur.state),
          });
        }
      }
    }
    cur = null;
  };
  for (const line of text.split('\n')) {
    const v = line.slice(1);
    switch (line[0]) {
      case 'p': push(); pid = Number(v); break;
      case 'f': push(); cur = { proto: '', name: '', state: '' }; break;
      case 'P': if (cur) cur.proto = v; break;
      case 'n': if (cur) cur.name = v; break;
      case 'T': if (cur && v.startsWith('ST=')) cur.state = v.slice(3); break;
      default:
    }
  }
  push();
  return out;
}

// ---------- Prozessdaten ----------

let winCache = { at: 0, map: new Map() };

async function winProcesses(pids) {
  const known = pids.every((p) => winCache.map.has(p));
  if (known && Date.now() - winCache.at < 30000) return winCache.map;
  const map = new Map();
  try {
    const script = '[Console]::OutputEncoding=[Text.Encoding]::UTF8;'
      + '$p=@(Get-CimInstance Win32_Process|Select-Object ProcessId,Name,ExecutablePath,CommandLine);'
      + "$s=@(Get-CimInstance Win32_Service -Filter 'ProcessId>0'|Select-Object ProcessId,DisplayName);"
      + '@{p=$p;s=$s}|ConvertTo-Json -Depth 3 -Compress';
    const j = JSON.parse(await run('powershell.exe', ['-NoProfile', '-NonInteractive', '-Command', script]));
    for (const p of j.p) map.set(p.ProcessId, { name: p.Name, path: p.ExecutablePath || '', cmd: p.CommandLine || '', services: [] });
    for (const s of j.s) map.get(s.ProcessId)?.services.push(s.DisplayName);
  } catch {
    const csv = await run('tasklist', ['/FO', 'CSV', '/NH']);
    for (const line of csv.split(/\r?\n/)) {
      const m = /^"([^"]*)","(\d+)"/.exec(line);
      if (m) map.set(Number(m[2]), { name: m[1], path: '', cmd: '', services: [] });
    }
  }
  // Inzwischen beendete PIDs merken, sonst liefe die Abfrage bei jeder Aktualisierung neu.
  for (const p of pids) if (!map.has(p)) map.set(p, { name: '', path: '', cmd: '', services: [] });
  winCache = { at: Date.now(), map };
  return map;
}

async function unixProcess(pid) {
  let comm = ''; let cmd = '';
  try {
    comm = (await run('ps', ['-p', String(pid), '-o', 'comm='])).trim();
    cmd = (await run('ps', ['-p', String(pid), '-ww', '-o', 'args='])).trim();
  } catch { return null; }
  let exe = comm.startsWith('/') ? comm : '';
  if (process.platform === 'linux') {
    try { exe = (await fs.readlink(`/proc/${pid}/exe`)).replace(/ \(deleted\)$/, ''); } catch { /* fremder Prozess */ }
  }
  return { name: exe ? path.basename(exe) : comm, path: exe, cmd, services: [] };
}

async function currentName(pid) {
  if (WIN) {
    const csv = await run('tasklist', ['/FI', `PID eq ${pid}`, '/FO', 'CSV', '/NH']).catch(() => '');
    return /^\s*"([^"]*)","\d+"/m.exec(csv)?.[1] ?? null;
  }
  return (await unixProcess(pid))?.name ?? null;
}

async function listPorts() {
  let rows;
  if (WIN) {
    rows = parseNetstat(await run('netstat', ['-ano'], { encoding: 'latin1' }));
  } else {
    try {
      rows = parseLsof(await run('lsof', ['-nP', '-i', '-F', 'pfPnT'], { tolerant: true }));
    } catch (e) {
      if (e.code === 'ENOENT') throw new Error('Das Programm „lsof“ fehlt. Installiere es über die Paketverwaltung und lade neu.');
      if (e.code === 1) rows = []; else throw e; // lsof meldet 1, wenn nichts offen ist
    }
  }
  const pids = [...new Set(rows.map((r) => r.pid))];
  let info;
  if (WIN) info = await winProcesses(pids);
  else info = new Map(await Promise.all(pids.map(async (p) => [p, await unixProcess(p)])));

  // IPv4 und IPv6 desselben Ports zu einer Zeile zusammenfassen
  const merged = new Map();
  for (const r of rows) {
    const key = [r.proto, r.port, r.pid, r.listening, r.remote].join('|');
    const m = merged.get(key);
    if (m) { if (!m.addrs.includes(r.addr)) m.addrs.push(r.addr); continue; }
    const p = info.get(r.pid);
    merged.set(key, {
      key, proto: r.proto, port: r.port, pid: r.pid, listening: r.listening, remote: r.remote, state: r.state, addrs: [r.addr],
      app: p?.name || (r.pid === 0 ? 'System' : 'Unbekannt'),
      path: p?.path || '', cmd: p?.cmd || '', services: p?.services || [],
      protected: isProtected(r.pid, p?.name || ''),
    });
  }
  return [...merged.values()].sort((a, b) => a.port - b.port || a.proto.localeCompare(b.proto));
}

// ---------- Beenden ----------

const CRITICAL = new Set(['system', 'registry', 'smss.exe', 'csrss.exe', 'wininit.exe', 'winlogon.exe', 'services.exe',
  'lsass.exe', 'launchd', 'kernel_task', 'windowserver', 'systemd', 'init']);
let ownPids = () => [process.pid];
function setOwnPids(fn) { ownPids = fn; }

function isProtected(pid, name) {
  if (pid <= (WIN ? 4 : 1)) return 'Gehört zum Betriebssystem';
  if (ownPids().includes(pid)) return 'Das ist Hafenmeister selbst';
  if (CRITICAL.has(name.toLowerCase())) return 'Gehört zum Betriebssystem';
  return '';
}

function alive(pid) {
  try { process.kill(pid, 0); return true; } catch (e) { return e.code === 'EPERM'; }
}
async function waitGone(pid, ms) {
  const end = Date.now() + ms;
  while (Date.now() < end) {
    if (!alive(pid)) return true;
    await new Promise((r) => setTimeout(r, 100));
  }
  return !alive(pid);
}

// Ergebnis: 'ended' | 'gone' | 'changed' | 'running' | 'denied'
async function endProcess({ pid, name, force = false, elevate = false }) {
  if (!Number.isInteger(pid) || pid <= 0) throw new Error('Ungültige Prozess-ID.');
  const now = await currentName(pid);
  if (now === null && !alive(pid)) return 'gone';
  // Prozess-IDs werden wiederverwendet: nur beenden, wenn dahinter noch dieselbe App steckt.
  if (now !== null && name && name !== 'Unbekannt' && now.toLowerCase() !== name.toLowerCase()) return 'changed';
  const why = isProtected(pid, now || name || '');
  if (why) throw new Error(`${why} und lässt sich hier nicht beenden.`);

  if (WIN) {
    if (elevate) {
      const ps = `Start-Process taskkill.exe -ArgumentList '/PID ${pid} /F' -Verb RunAs -WindowStyle Hidden -Wait`;
      try { await run('powershell.exe', ['-NoProfile', '-NonInteractive', '-Command', ps], { timeout: 120000 }); } catch { return 'denied'; }
      return (await waitGone(pid, 3000)) ? 'ended' : 'denied';
    }
    let failed = false;
    await run('taskkill', ['/PID', String(pid), ...(force ? ['/F'] : [])]).catch(() => { failed = true; });
    if (failed && alive(pid)) return force ? 'denied' : 'running';
  } else {
    try { process.kill(pid, force ? 'SIGKILL' : 'SIGTERM'); } catch (e) {
      if (e.code === 'ESRCH') return 'gone';
      if (e.code === 'EPERM') return 'denied';
      throw e;
    }
  }
  return (await waitGone(pid, 3000)) ? 'ended' : 'running';
}

// ---------- Scan ----------

function probe(host, port, timeout) {
  return new Promise((resolve) => {
    const s = new net.Socket();
    let done = false;
    const end = (ok) => { if (!done) { done = true; s.destroy(); resolve(ok); } };
    s.setTimeout(timeout);
    // Ein lokaler Verbindungsversuch kann zufällig sich selbst treffen; das ist kein offener Port.
    s.once('connect', () => end(s.localPort !== port));
    s.once('timeout', () => end(false));
    s.once('error', () => end(false));
    s.connect({ host, port });
  });
}

async function scan({ host, from, to, ports }, onUpdate, signal) {
  host = String(host || '').trim();
  if (!/^[a-zA-Z0-9.:_-]{1,253}$/.test(host)) throw new Error('Gib einen Rechnernamen oder eine IP-Adresse ein, zum Beispiel localhost oder 192.168.0.10.');
  let list = ports;
  if (!list) {
    if (!(Number.isInteger(from) && Number.isInteger(to) && from >= 1 && to <= 65535 && from <= to)) {
      throw new Error('Der Portbereich muss zwischen 1 und 65535 liegen, der erste Wert darf nicht größer als der zweite sein.');
    }
    list = Array.from({ length: to - from + 1 }, (_, i) => from + i);
  }
  let targets;
  const local = /^(localhost|127\.0\.0\.1|::1)$/i.test(host);
  if (host.toLowerCase() === 'localhost') targets = ['127.0.0.1', '::1'];
  else {
    try { targets = [(await dns.lookup(host)).address]; } catch { throw new Error(`„${host}“ wurde nicht gefunden. Prüfe die Schreibweise und die Netzwerkverbindung.`); }
  }
  const timeout = local ? 400 : 1000;
  let next = 0; let done = 0; let last = 0;
  const open = [];
  const worker = async () => {
    while (next < list.length && !signal.aborted) {
      const port = list[next++];
      const hits = await Promise.all(targets.map((t) => probe(t, port, timeout)));
      done++;
      const hit = hits.some(Boolean);
      if (hit) open.push(port);
      if (hit || Date.now() - last > 120) { last = Date.now(); onUpdate({ done, total: list.length, at: port, open: [...open] }); }
    }
  };
  await Promise.all(Array.from({ length: 200 }, worker));
  return { open: open.sort((a, b) => a - b), done, total: list.length, local, address: targets[0], aborted: signal.aborted };
}

module.exports = { listPorts, endProcess, scan, setOwnPids, parseNetstat, parseLsof };
