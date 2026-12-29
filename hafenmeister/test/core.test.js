const test = require('node:test'); const assert = require('node:assert');
const fs = require('node:fs'); const path = require('node:path'); const os = require('node:os'); const net = require('node:net');
const { spawn } = require('node:child_process');
const N = require('../lib/net'); const F = require('../lib/files');
const live = () => new AbortController().signal; const noop = () => {};
const tmp = () => { const d = fs.mkdtempSync(path.join(os.tmpdir(), 'hm-')); fs.mkdirSync(`${d}/a`); fs.mkdirSync(`${d}/b`); return d; };
const T = (sources, dest, mode, conflict, sig) => F.transfer({ sources, dest, mode, conflict }, noop, sig || live());

test('netstat: deutsches Windows', () => {
  const r = N.parseNetstat(`
Aktive Verbindungen

  Proto  Lokale Adresse         Remoteadresse          Status           PID
  TCP    0.0.0.0:135            0.0.0.0:0              ABH\u0099REN         1044
  TCP    127.0.0.1:5000         127.0.0.1:61234        HERGESTELLT     9001
  TCP    [::1]:3000             [::]:0                 ABH\u0099REN         42
  TCP    10.0.0.5:50000         1.2.3.4:443            SCHLIESSEN_WARTEN 77
  UDP    [fe80::1%12]:1900      *:*                                    3820
`);
  assert.equal(r.length, 5);
  assert.deepEqual(r.map((x) => [x.port, x.pid, x.listening]), [[135, 1044, true], [5000, 9001, false], [3000, 42, true], [50000, 77, false], [1900, 3820, true]]);
  assert.equal(r[1].state, 'Verbunden'); assert.equal(r[2].addr, '::1'); assert.equal(r[4].addr, 'fe80::1');
});

test('Port finden, scannen, beenden; falscher Name beendet nichts', async () => {
  const c = spawn(process.execPath, ['-e', 'require("net").createServer().listen(0,"127.0.0.1",function(){console.log(this.address().port)})']);
  const port = Number(await new Promise((r) => c.stdout.once('data', r)));
  const row = (await N.listPorts()).find((x) => x.port === port);
  assert.equal(row.pid, c.pid); assert.ok(row.app);
  const s = await N.scan({ host: 'localhost', from: port, to: port }, noop, live());
  assert.deepEqual(s.open, [port]);
  assert.equal(await N.endProcess({ pid: c.pid, name: 'andere.exe' }), 'changed'); assert.equal(c.exitCode, null);
  const gone = new Promise((r) => c.once('exit', r));
  assert.equal(await N.endProcess({ pid: c.pid, name: row.app }), 'ended'); await gone;
  await assert.rejects(N.endProcess({ pid: process.pid, name: '' }));
});

test('Prozess, der SIGTERM ignoriert, braucht „sofort beenden“', { skip: process.platform === 'win32' }, async () => {
  const c = spawn(process.execPath, ['-e', 'process.on("SIGTERM",()=>{});console.log(1);setInterval(()=>{},1e3)']);
  await new Promise((r) => c.stdout.once('data', r));
  assert.equal(await N.endProcess({ pid: c.pid }), 'running');
  assert.equal(await N.endProcess({ pid: c.pid, force: true }), 'ended');
});

test('Scan lehnt ungültige Eingaben ab', async () => {
  await assert.rejects(N.scan({ host: 'a b', from: 1, to: 2 }, noop, live()));
  await assert.rejects(N.scan({ host: 'localhost', from: 9, to: 2 }, noop, live()));
});

test('Kopieren, Konflikte, Zusammenführen', async () => {
  const d = tmp(); fs.mkdirSync(`${d}/a/o/u`, { recursive: true });
  fs.writeFileSync(`${d}/a/o/x.txt`, 'neu'); fs.writeFileSync(`${d}/a/o/u/y.txt`, 'y');
  assert.deepEqual((await T([`${d}/a/o`], `${d}/b`, 'copy')).errors, []);
  assert.equal(fs.readFileSync(`${d}/b/o/u/y.txt`, 'utf8'), 'y');
  fs.writeFileSync(`${d}/b/o/x.txt`, 'alt'); fs.writeFileSync(`${d}/b/o/extra`, 'e');
  assert.deepEqual(await F.conflicts([`${d}/a/o`], `${d}/b`), [{ name: 'o', dir: true }]);
  await T([`${d}/a/o`], `${d}/b`, 'copy', 'skip'); assert.equal(fs.readFileSync(`${d}/b/o/x.txt`, 'utf8'), 'alt');
  await T([`${d}/a/o`], `${d}/b`, 'copy', 'rename'); assert.ok(fs.existsSync(`${d}/b/o (2)/x.txt`));
  await T([`${d}/a/o`], `${d}/b`, 'copy', 'overwrite'); assert.equal(fs.readFileSync(`${d}/b/o/x.txt`, 'utf8'), 'neu'); assert.ok(fs.existsSync(`${d}/b/o/extra`));
  await T([`${d}/a/o/x.txt`], `${d}/a/o`, 'copy'); assert.ok(fs.existsSync(`${d}/a/o/x (2).txt`));
});

test('Verschieben: Übersprungenes bleibt, Ordner nie in sich selbst', async () => {
  const d = tmp(); fs.mkdirSync(`${d}/a/o`); fs.mkdirSync(`${d}/b/o`);
  for (const [p, v] of [['a/o/1', 'neu'], ['a/o/2', '2'], ['b/o/1', 'alt']]) fs.writeFileSync(`${d}/${p}`, v);
  const r = await T([`${d}/a/o`], `${d}/b`, 'move', 'skip');
  assert.equal(r.skipped, 1); assert.equal(fs.readFileSync(`${d}/a/o/1`, 'utf8'), 'neu'); assert.equal(fs.readFileSync(`${d}/b/o/1`, 'utf8'), 'alt'); assert.ok(!fs.existsSync(`${d}/a/o/2`));
  await T([`${d}/a/o`], `${d}/b`, 'move', 'overwrite'); assert.ok(!fs.existsSync(`${d}/a/o`)); assert.equal(fs.readFileSync(`${d}/b/o/1`, 'utf8'), 'neu');
  fs.mkdirSync(`${d}/b/o/tief`);
  assert.equal((await T([`${d}/b/o`], `${d}/b/o/tief`, 'move')).errors.length, 1); assert.ok(fs.existsSync(`${d}/b/o/1`));
});

test('Verschieben über Laufwerksgrenzen', { skip: process.platform !== 'linux' }, async (t) => {
  const d = tmp(); const e = fs.mkdtempSync('/dev/shm/hm-');
  if (fs.statSync(d).dev === fs.statSync(e).dev) return t.skip('nur ein Dateisystem');
  fs.mkdirSync(`${d}/a/o`); fs.writeFileSync(`${d}/a/o/g`, Buffer.alloc(20 << 20, 7));
  const r = await T([`${d}/a/o`], e, 'move'); assert.deepEqual(r.errors, []);
  assert.equal(fs.statSync(`${e}/o/g`).size, 20 << 20); assert.ok(!fs.existsSync(`${d}/a/o`)); fs.rmSync(e, { recursive: true });
});

test('Abbruch lässt vorhandene Datei heil und keine Reste zurück', async () => {
  const d = tmp(); fs.writeFileSync(`${d}/a/g`, Buffer.alloc(200 << 20)); fs.writeFileSync(`${d}/b/g`, 'alt');
  const c = new AbortController();
  const r = await F.transfer({ sources: [`${d}/a/g`], dest: `${d}/b`, mode: 'move', conflict: 'overwrite' }, noop, c.signal);
  assert.equal(r.errors.length, 0); // gleiche Platte: Umbenennen
  fs.renameSync(`${d}/b/g`, `${d}/a/g`); fs.writeFileSync(`${d}/b/g`, 'alt');
  const poll = setInterval(() => { if (fs.readdirSync(`${d}/b`).some((n) => n.endsWith('.teil'))) c.abort(); }, 1);
  const r2 = await F.transfer({ sources: [`${d}/a/g`], dest: `${d}/b`, mode: 'copy', conflict: 'overwrite' }, noop, c.signal);
  clearInterval(poll);
  assert.ok(r2.aborted); assert.equal(fs.statSync(`${d}/b/g`).size, 3); assert.deepEqual(fs.readdirSync(`${d}/b`), ['g']);
  fs.rmSync(d, { recursive: true });
});

test('Umbenennen überschreibt nichts', async () => {
  const d = tmp(); await assert.rejects(F.rename(`${d}/a`, 'b')); await assert.rejects(F.rename(`${d}/a`, 'x/y')); assert.equal(await F.rename(`${d}/a`, 'c'), 'c');
});
