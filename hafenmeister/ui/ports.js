'use strict';
(() => {
  const api = window.api;
  const KNOWN = {
    20: 'FTP-Daten', 21: 'FTP', 22: 'SSH', 23: 'Telnet', 25: 'SMTP', 53: 'DNS', 67: 'DHCP', 80: 'HTTP', 110: 'POP3', 123: 'NTP', 135: 'Windows RPC',
    137: 'NetBIOS', 138: 'NetBIOS', 139: 'NetBIOS', 143: 'IMAP', 389: 'LDAP', 443: 'HTTPS', 445: 'Dateifreigabe (SMB)', 465: 'SMTPS', 587: 'SMTP',
    631: 'Drucken (IPP)', 993: 'IMAPS', 995: 'POP3S', 1433: 'SQL Server', 1521: 'Oracle', 1883: 'MQTT', 2049: 'NFS', 2375: 'Docker', 3000: 'Webentwicklung',
    3306: 'MySQL', 3389: 'Remotedesktop', 4200: 'Angular', 5000: 'Webentwicklung', 5037: 'Android ADB', 5173: 'Vite', 5353: 'mDNS', 5432: 'PostgreSQL', 5555: 'Android ADB',
    5672: 'RabbitMQ', 5900: 'VNC', 5985: 'WinRM', 6379: 'Redis', 7000: 'Webentwicklung', 8000: 'Webentwicklung', 8080: 'HTTP alternativ', 8443: 'HTTPS alternativ',
    8888: 'Jupyter', 9000: 'Webentwicklung', 9092: 'Kafka', 9200: 'Elasticsearch', 27017: 'MongoDB',
  };
  const COMMON = Object.keys(KNOWN).map(Number).concat([81, 111, 1080, 3001, 4000, 5001, 5174, 6443, 7001, 7071, 8001, 8081, 8088, 9001, 9090, 9100, 10000, 10250, 15672, 50051]);

  let mode = 'listen';
  let rows = [];
  let sort = { key: 'port', dir: 1 };
  let picked = null;           // auf der Karte gewählter Port
  let loading = false;
  let error = '';
  let scan = null;             // { id, host, local, open, done, total, at, running, aborted }
  let lastPaint = '';
  let firstLoad = true;

  // Jede Zone hat eine feste Breite, sonst wären die 1024 Systemports nicht zu erkennen.
  const posOf = (p) => (p < 1024 ? (p / 1024) * 25 : p < 49152 ? 25 + ((p - 1024) / 48128) * 50 : 75 + ((p - 49152) / 16384) * 25);
  const everywhere = (a) => a === '*' || a === '0.0.0.0' || a === '::';
  const loop = (a) => /^127\./.test(a) || a === '::1';
  const reach = (r) => (r.addrs.every(loop) ? 'Nur dieser PC' : r.addrs.some(everywhere) ? 'Aus dem Netzwerk' : r.addrs.filter((a) => !loop(a)).join(', '));

  const COLS = {
    listen: [['port', 'Port', '104px'], ['app', 'App', ''], ['pid', 'PID', '84px'], ['proto', 'Protokoll', '92px'], ['reach', 'Erreichbar', '170px'], [null, '', '120px']],
    all: [['port', 'Port', '104px'], ['app', 'App', ''], ['pid', 'PID', '84px'], ['proto', 'Protokoll', '92px'], ['remote', 'Gegenstelle', '220px'], ['state', 'Status', '160px'], [null, '', '120px']],
    scan: [['port', 'Offener Port', '150px'], ['app', 'App', ''], ['pid', 'PID', '84px'], [null, '', '120px']],
  };

  function visible() {
    const q = $('#port-search').value.trim().toLowerCase();
    let list;
    if (mode === 'scan') {
      list = (scan?.open || []).map((port) => {
        const owner = scan.local ? rows.find((r) => r.listening && r.proto === 'TCP' && r.port === port) : null;
        return owner ? { ...owner, key: `s${port}` } : { key: `s${port}`, port, app: '', pid: null, proto: 'TCP', addrs: [], services: [], cmd: '', path: '' };
      });
    } else {
      list = rows.filter((r) => (mode === 'all' || r.listening)
        && (!q || [r.port, r.pid, r.app, r.path, r.remote, KNOWN[r.port] || '', ...r.services].some((x) => String(x).toLowerCase().includes(q))));
    }
    if (picked != null) list = list.filter((r) => r.port === picked);
    const val = (r) => (sort.key === 'reach' ? reach(r) : r[sort.key] ?? '');
    return list.sort((a, b) => {
      const x = val(a); const y = val(b);
      return (typeof x === 'number' && typeof y === 'number' ? x - y : String(x).localeCompare(String(y), 'de', { numeric: true })) * sort.dir || a.port - b.port;
    });
  }

  function paintChart(list) {
    const chart = $('#chart');
    const width = chart.clientWidth || 1000;
    let ports;
    if (mode === 'scan') ports = [...new Set(scan?.open || [])];
    else ports = [...new Set((picked != null ? rows.filter((r) => mode === 'all' || r.listening) : list).map((r) => r.port))];
    ports.sort((a, b) => a - b);
    const kids = [0, 1, 2].map(() => h('div', { class: 'zone' }));
    let edge = -99;
    for (const p of ports) {
      const x = (posOf(p) / 100) * width;
      const half = String(p).length * 3.8 + 3;
      const show = x - half > edge && x - half > 0 && x + half < width;
      if (show) edge = x + half;
      const r = rows.find((q) => q.port === p && (q.listening || mode === 'all'));
      const app = mode === 'scan' && !scan?.local ? KNOWN[p] : r?.app;
      kids.push(h('button', {
        class: `tick${show ? '' : ' quiet'}${picked === p ? ' on' : ''}`, tabindex: '-1', style: { left: `${posOf(p)}%` },
        title: `Port ${p}${app ? `: ${app}` : ''}`, 'aria-label': `Port ${p}`,
        onclick: () => { picked = picked === p ? null : p; paint(true); },
      }, show ? h('span', {}, String(p)) : null));
    }
    if (scan?.running && mode === 'scan' && scan.at) kids.push(h('div', { class: 'sweep', style: { left: `${posOf(scan.at)}%` } }));
    chart.replaceChildren(...kids);
  }

  function note(list) {
    const n = $('#port-note');
    let text = '';
    if (mode === 'scan') {
      if (!scan) text = 'Findet offene TCP-Ports auf diesem PC oder auf einem anderen Rechner im Netzwerk.';
      else if (scan.running) text = `${scan.host}: ${scan.done.toLocaleString('de')} von ${scan.total.toLocaleString('de')} Ports geprüft, ${scan.open.length} offen`;
      else text = `${scan.host}: ${scan.open.length} offen, ${scan.done.toLocaleString('de')} Ports geprüft${scan.aborted ? ' (Scan abgebrochen)' : ''}`;
    } else if (!firstLoad && !error) {
      const apps = new Set(list.map((r) => r.pid)).size;
      text = `${list.length} ${mode === 'listen' ? 'belegte Ports' : 'Einträge'}, ${apps} ${apps === 1 ? 'App' : 'Apps'}`;
    }
    n.replaceChildren(text);
    if (picked != null) n.append(`${text ? '. ' : ''}Nur Port ${picked} wird gezeigt. `, h('button', { onclick: () => { picked = null; paint(true); } }, 'Alle zeigen'));
  }

  function paint(force) {
    const list = visible();
    const stamp = JSON.stringify([mode, sort, picked, list, error, loading && firstLoad, scan]);
    if (!force && stamp === lastPaint) return;
    lastPaint = stamp;
    const focusKey = document.activeElement?.dataset?.key;

    paintChart(list); note(list);
    const cols = COLS[mode];
    $('#port-table thead').replaceChildren(h('tr', {}, cols.map(([key, label, width]) => h('th', {
      style: { width }, 'aria-sort': key && sort.key === key ? (sort.dir > 0 ? 'ascending' : 'descending') : null,
    }, key ? h('button', { onclick: () => { sort = { key, dir: sort.key === key ? -sort.dir : 1 }; paint(true); } }, label + (sort.key === key ? (sort.dir > 0 ? ' ▲' : ' ▼') : '')) : null))));

    $('#port-table tbody').replaceChildren(...list.map((r) => h('tr', { class: picked === r.port ? 'on' : '' }, cols.map(([key]) => {
      if (key === 'port') return h('td', { class: 'port' }, String(r.port));
      if (key === 'app') {
        const sub = r.services.length ? r.services.join(', ') : (r.app && KNOWN[r.port] ? `üblicher Port für ${KNOWN[r.port]}` : r.path);
        return h('td', { title: r.cmd || r.path }, h('span', { class: 'app' }, r.app || KNOWN[r.port] || 'Unbekannter Dienst'), sub ? h('span', { class: 'sub' }, sub) : null);
      }
      if (key === 'pid') return h('td', {}, r.pid == null ? '' : String(r.pid));
      if (key === 'reach') { const t = reach(r); return h('td', { title: r.addrs.join(', '), class: t === 'Nur dieser PC' ? '' : 'open-net' }, t); }
      if (key) return h('td', { title: r[key] }, r[key] || '');
      if (r.pid == null) return h('td', {});
      return h('td', { class: 'act' }, h('button', {
        disabled: Boolean(r.protected), title: r.protected || `${r.app} beenden`, 'data-key': r.key, 'aria-label': `${r.app} auf Port ${r.port} beenden`, onclick: () => end(r),
      }, 'Beenden'));
    }))));

    const empty = $('#port-empty');
    empty.hidden = list.length > 0;
    if (error && mode !== 'scan') empty.textContent = error;
    else if (mode === 'scan') empty.textContent = !scan ? 'Wähle Rechner und Bereich und starte den Scan.' : scan.running ? 'Noch kein offener Port gefunden.' : 'Kein offener Port in diesem Bereich. Eine Firewall kann Ports verbergen.';
    else if (firstLoad) empty.textContent = 'Ports werden gelesen …';
    else empty.textContent = $('#port-search').value ? 'Kein Treffer. Suche nach einer Portnummer, einem App-Namen oder einer PID.' : 'Zurzeit ist kein Port belegt.';
    if (focusKey) $(`#port-table [data-key="${CSS.escape(focusKey)}"]`)?.focus();
  }

  async function load() {
    if (loading) return;
    loading = true;
    try { rows = await api.ports.list(); error = ''; } catch (e) { error = `Die Ports lassen sich nicht lesen. ${e.message}`; rows = []; }
    loading = false; firstLoad = false;
    paint();
  }

  async function end(r) {
    const mine = [...new Set(rows.filter((x) => x.pid === r.pid && x.listening).map((x) => x.port))].sort((a, b) => a - b);
    const body = [`Prozess ${r.pid}${r.path ? `, ${r.path}` : ''}`];
    if (mine.length) body.push(`Dadurch ${mine.length === 1 ? 'wird Port' : 'werden die Ports'} ${mine.slice(0, 12).join(', ')}${mine.length > 12 ? ` und ${mine.length - 12} weitere` : ''} frei.`);
    if (r.services.length) body.push(`Betroffene Windows-Dienste: ${r.services.join(', ')}.`);
    body.push('Nicht gespeicherte Änderungen in der App gehen verloren.');
    if (await ask({ title: `${r.app} beenden?`, body, buttons: [{ label: 'Beenden', value: 'ok', kind: 'danger' }] }) !== 'ok') return;
    let opts = {};
    for (;;) {
      let res;
      toast(`${r.app} wird beendet …`);
      try { res = await api.ports.end({ pid: r.pid, name: r.app, ...opts }); } catch (e) { $('#toast').hidden = true; await showError(`${r.app} läuft weiter`, e); break; }
      if (res === 'ended') { toast(`${r.app} wurde beendet.`); break; }
      if (res === 'gone') { toast(`${r.app} lief schon nicht mehr.`); break; }
      if (res === 'changed') { toast('Hinter dieser PID steckt inzwischen eine andere App. Es wurde nichts beendet.'); break; }
      $('#toast').hidden = true;
      if (res === 'running') {
        if (await ask({ title: `${r.app} läuft noch`, body: 'Die App hat sich nicht selbst geschlossen. Du kannst sie sofort beenden, ohne dass sie noch etwas speichert.', buttons: [{ label: 'Sofort beenden', value: 'ok', kind: 'danger' }] }) !== 'ok') break;
        opts = { force: true };
      } else if (api.platform === 'win32' && !opts.elevate) {
        if (await ask({ title: 'Administratorrechte nötig', body: `Windows erlaubt das Beenden von ${r.app} nur mit Administratorrechten.`, buttons: [{ label: 'Als Administrator beenden', value: 'ok', kind: 'danger' }] }) !== 'ok') break;
        opts = { elevate: true };
      } else {
        await ask({ title: `${r.app} läuft weiter`, body: 'Der Prozess gehört einem anderen Benutzer oder dem System. Dein Konto darf ihn nicht beenden.' });
        break;
      }
    }
    await load();
  }

  function setMode(m) {
    mode = m; picked = null;
    if (!COLS[m].some(([k]) => k === sort.key)) sort = { key: 'port', dir: 1 };
    $$('#port-mode button').forEach((b) => b.setAttribute('aria-pressed', String(b.dataset.mode === m)));
    $('#list-tools').hidden = m === 'scan'; $('#scan-tools').hidden = m !== 'scan';
    if (m === 'scan') $('#port-search').value = '';
    paint(true);
  }
  $$('#port-mode button').forEach((b) => { b.onclick = () => setMode(b.dataset.mode); });
  $('#port-search').oninput = () => paint(true);
  $('#port-reload').onclick = async () => { await load(); toast('Liste aktualisiert.'); };
  $('#scan-range').onchange = (e) => { $('#scan-custom').hidden = e.target.value !== 'custom'; };

  $('#scan-tools').onsubmit = async (e) => {
    e.preventDefault();
    if (scan?.running) { api.cancel(scan.id); return; }
    const range = $('#scan-range').value;
    const req = { host: $('#scan-host').value };
    if (range === 'common') req.ports = [...new Set(COMMON)].sort((a, b) => a - b);
    else [req.from, req.to] = range === 'custom' ? [Number($('#scan-from').value), Number($('#scan-to').value)] : range.split('-').map(Number);
    const before = scan;
    const id = crypto.randomUUID();
    picked = null;
    scan = { id, host: req.host.trim(), open: [], done: 0, total: req.ports?.length || Math.max(0, req.to - req.from + 1), running: true, local: /^(localhost|127\.0\.0\.1|::1)$/i.test(req.host.trim()) };
    $('#scan-go').textContent = 'Scan abbrechen'; paint(true);
    try {
      const res = await api.ports.scan(id, req);
      scan = { ...scan, ...res, running: false };
      if (scan.local) await load();
    } catch (err) { scan = before; await showError('Scan nicht gestartet', err); }
    $('#scan-go').textContent = 'Scan starten'; paint(true);
  };
  api.ports.onScan((u) => { if (scan?.id === u.id && scan.running) { Object.assign(scan, u); if (mode === 'scan') paint(); } });

  setInterval(() => { if (currentView === 'ports' && $('#port-auto').checked && !document.hidden && !$('#dialog').open) load(); }, 3000);
  document.addEventListener('view', (e) => { if (e.detail === 'ports') { paint(true); load(); } });
  new ResizeObserver(() => { if (currentView === 'ports') paint(true); }).observe($('#chart'));
})();
