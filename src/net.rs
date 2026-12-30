//! Ports auflisten, Host scannen, Prozesse beenden. Unterstützt Windows, macOS und Linux.
use crate::msg;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::io::{self, Read};
use std::net::{IpAddr, SocketAddr, TcpStream, ToSocketAddrs};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Mutex;
use std::thread;
use std::time::{Duration, Instant};
use sysinfo::{ProcessesToUpdate, System};

const WIN: bool = cfg!(windows);

/// Führt ein Programm mit Zeitgrenze aus und liefert Exit-Code und Ausgabe.
fn run(cmd: &str, args: &[&str], limit: Duration) -> io::Result<(Option<i32>, Vec<u8>)> {
    let mut c = Command::new(cmd);
    c.args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let mut child = c.spawn()?;
    let mut pipe = child.stdout.take().expect("stdout ist umgeleitet");
    let reader = thread::spawn(move || {
        let mut buf = Vec::new();
        pipe.read_to_end(&mut buf).map(|_| buf)
    });
    let end = Instant::now() + limit;
    let status = loop {
        if let Some(s) = child.try_wait()? {
            break s;
        }
        if Instant::now() > end {
            let _ = child.kill();
            let _ = child.wait();
            return Err(io::Error::new(io::ErrorKind::TimedOut, msg("err.no_answer", &[cmd])));
        }
        thread::sleep(Duration::from_millis(5));
    };
    let out = reader.join().map_err(|_| io::Error::other(msg("err.output_unreadable", &[])))??;
    Ok((status.code(), out))
}

const LIMIT: Duration = Duration::from_secs(20);

/// Zeitüberschreitungen sind schon eine fertige Meldung, alles andere bekommt den Programmnamen.
fn run_error(cmd: &str, e: &io::Error) -> String {
    if e.kind() == io::ErrorKind::TimedOut {
        e.to_string()
    } else {
        format!("{cmd}: {e}")
    }
}

#[cfg(windows)]
fn text(cmd: &str, args: &[&str]) -> Result<String, String> {
    match run(cmd, args, LIMIT) {
        Ok((Some(0), out)) => Ok(String::from_utf8_lossy(&out).into_owned()),
        Ok(_) => Err(msg("err.cmd_failed", &[cmd])),
        Err(e) => Err(run_error(cmd, &e)),
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub proto: String,
    pub addr: String,
    pub port: u16,
    pub pid: u32,
    pub listening: bool,
    pub remote: String,
    pub state: String,
}

fn split_addr(s: &str) -> (String, u16) {
    let Some((addr, port)) = s.rsplit_once(':') else { return (s.to_string(), 0) };
    let addr = addr.strip_prefix('[').unwrap_or(addr);
    let addr = addr.strip_suffix(']').unwrap_or(addr);
    let addr = addr.split('%').next().unwrap_or("");
    let addr = if addr.is_empty() { "*" } else { addr };
    (addr.to_string(), port.parse().unwrap_or(0))
}

// netstat übersetzt den Status (z. B. ABHÖREN). „Lauschend“ wird deshalb an der Gegenstelle mit Port 0 erkannt.
fn state_label(raw: &str) -> String {
    let s = raw.to_uppercase();
    let is = |a: &str, b: &str| s.starts_with(a) || s.starts_with(b);
    if is("ESTABLISHED", "HERGESTELLT") {
        "state.established".into()
    } else if is("TIME_WAIT", "WARTEND") {
        "state.time_wait".into()
    } else if is("CLOSE_WAIT", "SCHLIESSEN_WARTEN") {
        "state.close_wait".into()
    } else if is("SYN_SENT", "SYN_GESENDET") {
        "state.syn_sent".into()
    } else {
        raw.to_string()
    }
}

pub fn parse_netstat(input: &str) -> Vec<Row> {
    input
        .lines()
        .filter_map(|line| {
            let t: Vec<&str> = line.split_whitespace().collect();
            if t.len() < 4 || !matches!(t[0], "TCP" | "UDP") {
                return None;
            }
            let pid = t[t.len() - 1].parse().ok()?;
            let (addr, port) = split_addr(t[1]);
            let listening = t[0] == "UDP" || split_addr(t[2]).1 == 0;
            Some(Row {
                proto: t[0].into(),
                addr,
                port,
                pid,
                listening,
                remote: if listening { String::new() } else { t[2].into() },
                state: if listening { "state.listen".into() } else { state_label(&t[3..t.len() - 1].join(" ")) },
            })
        })
        .collect()
}

#[derive(Default)]
struct LsofFile {
    proto: String,
    name: String,
    state: String,
}

fn push_lsof(out: &mut Vec<Row>, pid: u32, file: Option<LsofFile>) {
    let Some(f) = file.filter(|f| !f.name.is_empty()) else { return };
    let mut parts = f.name.split("->");
    let (addr, port) = split_addr(parts.next().unwrap_or(""));
    let remote = parts.next().unwrap_or("");
    if port == 0 {
        return;
    }
    let listening = remote.is_empty() && (f.proto == "UDP" || f.state == "LISTEN");
    if listening || !remote.is_empty() {
        let state = if listening { "state.listen".into() } else { state_label(&f.state) };
        out.push(Row { proto: f.proto, addr, port, pid, listening, remote: remote.into(), state });
    }
}

pub fn parse_lsof(input: &str) -> Vec<Row> {
    let mut out = Vec::new();
    let mut pid = 0;
    let mut cur: Option<LsofFile> = None;
    for line in input.lines() {
        let mut chars = line.chars();
        let Some(tag) = chars.next() else { continue };
        let v = chars.as_str();
        match tag {
            'p' => {
                push_lsof(&mut out, pid, cur.take());
                pid = v.parse().unwrap_or(0);
            }
            'f' => {
                push_lsof(&mut out, pid, cur.take());
                cur = Some(LsofFile::default());
            }
            'P' => {
                if let Some(c) = cur.as_mut() {
                    c.proto = v.into();
                }
            }
            'n' => {
                if let Some(c) = cur.as_mut() {
                    c.name = v.into();
                }
            }
            'T' => {
                if let (Some(c), Some(st)) = (cur.as_mut(), v.strip_prefix("ST=")) {
                    c.state = st.into();
                }
            }
            _ => {}
        }
    }
    push_lsof(&mut out, pid, cur.take());
    out
}

// ---------- Prozessdaten ----------

#[derive(Debug, Clone, Default)]
struct Proc {
    name: String,
    path: String,
    cmd: String,
    services: Vec<String>,
}

#[cfg(unix)]
fn processes(pids: &[u32]) -> Result<HashMap<u32, Proc>, String> {
    let list: Vec<String> = pids.iter().filter(|p| **p > 0).map(u32::to_string).collect();
    let mut map = HashMap::new();
    if list.is_empty() {
        return Ok(map);
    }
    let list = list.join(",");
    // ps meldet 1, wenn keine der PIDs mehr läuft; die Ausgabe zählt.
    let ps = |column: &str| -> Result<Vec<(u32, String)>, String> {
        let (_, out) = run("ps", &["-ww", "-o", "pid=", "-o", column, "-p", &list], LIMIT).map_err(|e| run_error("ps", &e))?;
        Ok(String::from_utf8_lossy(&out)
            .lines()
            .filter_map(|l| {
                let (pid, rest) = l.trim().split_once(' ')?;
                Some((pid.parse().ok()?, rest.trim().to_string()))
            })
            .collect())
    };
    for (pid, comm) in ps("comm=")? {
        #[allow(unused_mut)]
        let mut exe = if comm.starts_with('/') { comm.clone() } else { String::new() };
        #[cfg(target_os = "linux")]
        if let Ok(link) = std::fs::read_link(format!("/proc/{pid}/exe")) {
            exe = link.to_string_lossy().trim_end_matches(" (deleted)").to_string();
        }
        let name = std::path::Path::new(&exe).file_name().map_or(comm, |n| n.to_string_lossy().into_owned());
        map.insert(pid, Proc { name, path: exe, ..Proc::default() });
    }
    for (pid, args) in ps("args=")? {
        if let Some(p) = map.get_mut(&pid) {
            p.cmd = args;
        }
    }
    Ok(map)
}

#[cfg(windows)]
fn processes(pids: &[u32]) -> Result<HashMap<u32, Proc>, String> {
    static CACHE: Mutex<Option<(Instant, HashMap<u32, Proc>)>> = Mutex::new(None);
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((at, map)) = cache.as_ref() {
        if at.elapsed() < Duration::from_secs(30) && pids.iter().all(|p| map.contains_key(p)) {
            return Ok(map.clone());
        }
    }
    let mut map = match cim() {
        Some(m) => m,
        None => tasklist(&["/FO", "CSV", "/NH"])?.into_iter().map(|(pid, name)| (pid, Proc { name, ..Proc::default() })).collect(),
    };
    // Inzwischen beendete PIDs merken, sonst liefe die Abfrage bei jeder Aktualisierung neu.
    for p in pids {
        map.entry(*p).or_default();
    }
    *cache = Some((Instant::now(), map.clone()));
    Ok(map)
}

#[cfg(windows)]
fn cim() -> Option<HashMap<u32, Proc>> {
    let script = "[Console]::OutputEncoding=[Text.Encoding]::UTF8;\
        $p=@(Get-CimInstance Win32_Process|Select-Object ProcessId,Name,ExecutablePath,CommandLine);\
        $s=@(Get-CimInstance Win32_Service -Filter 'ProcessId>0'|Select-Object ProcessId,DisplayName);\
        @{p=$p;s=$s}|ConvertTo-Json -Depth 3 -Compress";
    let out = text("powershell.exe", &["-NoProfile", "-NonInteractive", "-Command", script]).ok()?;
    let j: serde_json::Value = serde_json::from_str(out.trim_start_matches('\u{feff}').trim()).ok()?;
    let s = |v: &serde_json::Value| v.as_str().unwrap_or("").to_string();
    let mut map = HashMap::new();
    for p in j["p"].as_array()? {
        let pid = p["ProcessId"].as_u64()? as u32;
        map.insert(pid, Proc { name: s(&p["Name"]), path: s(&p["ExecutablePath"]), cmd: s(&p["CommandLine"]), services: Vec::new() });
    }
    for svc in j["s"].as_array()? {
        if let Some(p) = svc["ProcessId"].as_u64().and_then(|id| map.get_mut(&(id as u32))) {
            p.services.push(s(&svc["DisplayName"]));
        }
    }
    Some(map)
}

#[cfg(windows)]
fn tasklist(args: &[&str]) -> Result<Vec<(u32, String)>, String> {
    Ok(text("tasklist", args)?
        .lines()
        .filter_map(|l| {
            let mut f = l.trim().strip_prefix('"')?.split("\",\"");
            let name = f.next()?.to_string();
            let pid = f.next()?.trim_end_matches('"').parse().ok()?;
            Some((pid, name))
        })
        .collect())
}

fn current_name(pid: u32) -> Option<String> {
    #[cfg(windows)]
    {
        let filter = format!("PID eq {pid}");
        tasklist(&["/FI", &filter, "/FO", "CSV", "/NH"]).ok()?.into_iter().next().map(|(_, n)| n)
    }
    #[cfg(unix)]
    {
        processes(&[pid]).ok()?.remove(&pid).map(|p| p.name)
    }
}

/// Die eigene PID und die Hilfsprozesse der Oberfläche. Von hier geöffnete Programme zählen nicht dazu.
fn own_pids() -> HashSet<u32> {
    let me = std::process::id();
    let mut sys = System::new();
    sys.refresh_processes(ProcessesToUpdate::All, true);
    let mut own = HashSet::from([me]);
    for (pid, p) in sys.processes() {
        let name = p.name().to_string_lossy().to_lowercase();
        if !(name.contains("webview") || name.contains("webkit")) {
            continue;
        }
        let mut parent = p.parent();
        for _ in 0..16 {
            let Some(id) = parent else { break };
            if id.as_u32() == me {
                own.insert(pid.as_u32());
                break;
            }
            parent = sys.process(id).and_then(|x| x.parent());
        }
    }
    own
}

#[derive(Debug, Clone, Serialize)]
pub struct PortEntry {
    pub key: String,
    pub proto: String,
    pub port: u16,
    pub pid: u32,
    pub listening: bool,
    pub remote: String,
    pub state: String,
    pub addrs: Vec<String>,
    pub app: String,
    pub path: String,
    pub cmd: String,
    pub services: Vec<String>,
    pub protected: String,
}

fn read_rows() -> Result<Vec<Row>, String> {
    if WIN {
        let (code, out) = run("netstat", &["-ano"], LIMIT).map_err(|e| run_error("netstat", &e))?;
        if code != Some(0) {
            return Err(msg("err.cmd_failed", &["netstat"]));
        }
        // latin1: jedes Byte ist ein Zeichen
        return Ok(parse_netstat(&out.iter().map(|&b| b as char).collect::<String>()));
    }
    let (code, out) = run("lsof", &["-nP", "-i", "-F", "pfPnT"], LIMIT).map_err(|e| {
        if e.kind() == io::ErrorKind::NotFound {
            msg("err.lsof_missing", &[])
        } else {
            run_error("lsof", &e)
        }
    })?;
    // lsof meldet 1, wenn nichts offen ist
    if out.is_empty() && !matches!(code, Some(0 | 1)) {
        return Err(msg("err.cmd_failed", &["lsof"]));
    }
    Ok(parse_lsof(&String::from_utf8_lossy(&out)))
}

pub fn list_ports() -> Result<Vec<PortEntry>, String> {
    let rows = read_rows()?;
    let mut pids: Vec<u32> = rows.iter().map(|r| r.pid).collect();
    pids.sort_unstable();
    pids.dedup();
    let info = processes(&pids)?;
    let own = own_pids();

    // IPv4 und IPv6 desselben Ports zu einer Zeile zusammenfassen
    let mut out: Vec<PortEntry> = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();
    for r in rows {
        let key = format!("{}|{}|{}|{}|{}", r.proto, r.port, r.pid, r.listening, r.remote);
        if let Some(&i) = index.get(&key) {
            if !out[i].addrs.contains(&r.addr) {
                out[i].addrs.push(r.addr);
            }
            continue;
        }
        let p = info.get(&r.pid).cloned().unwrap_or_default();
        let protected = protection(r.pid, &p.name, &own).to_string();
        let app = match (p.name.is_empty(), r.pid) {
            (false, _) => p.name,
            (true, 0) => "System".into(),
            _ => String::new(),
        };
        index.insert(key.clone(), out.len());
        out.push(PortEntry {
            key,
            proto: r.proto,
            port: r.port,
            pid: r.pid,
            listening: r.listening,
            remote: r.remote,
            state: r.state,
            addrs: vec![r.addr],
            app,
            path: p.path,
            cmd: p.cmd,
            services: p.services,
            protected,
        });
    }
    out.sort_by(|a, b| a.port.cmp(&b.port).then_with(|| a.proto.cmp(&b.proto)));
    Ok(out)
}

// ---------- Beenden ----------

const CRITICAL: [&str; 14] = [
    "system", "registry", "smss.exe", "csrss.exe", "wininit.exe", "winlogon.exe", "services.exe", "lsass.exe", "launchd",
    "kernel_task", "windowserver", "systemd", "init", "memory compression",
];

fn protection(pid: u32, name: &str, own: &HashSet<u32>) -> &'static str {
    if pid <= if WIN { 4 } else { 1 } {
        "protect.os"
    } else if own.contains(&pid) {
        "protect.self"
    } else if CRITICAL.contains(&name.to_lowercase().as_str()) {
        "protect.os"
    } else {
        ""
    }
}

#[cfg(unix)]
fn alive(pid: u32) -> bool {
    // SAFETY: Signal 0 prüft nur, ob der Prozess existiert.
    let r = unsafe { libc::kill(pid as libc::pid_t, 0) };
    r == 0 || io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

#[cfg(windows)]
fn alive(pid: u32) -> bool {
    let id = sysinfo::Pid::from_u32(pid);
    let mut sys = System::new();
    sys.refresh_processes(ProcessesToUpdate::Some(&[id]), true);
    sys.process(id).is_some()
}

fn wait_gone(pid: u32) -> bool {
    let end = Instant::now() + Duration::from_secs(3);
    while Instant::now() < end {
        if !alive(pid) {
            return true;
        }
        thread::sleep(Duration::from_millis(100));
    }
    !alive(pid)
}

#[derive(Debug, Default, Deserialize)]
pub struct EndRequest {
    pub pid: i64,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub force: bool,
    #[serde(default)]
    pub elevate: bool,
}

/// Ergebnis: "ended" | "gone" | "changed" | "running" | "denied"
pub fn end_process(req: &EndRequest) -> Result<&'static str, String> {
    // Werte über i32::MAX würden bei kill() negativ und träfen ganze Prozessgruppen.
    let pid = match i32::try_from(req.pid) {
        Ok(p) if p > 0 => p as u32,
        _ => return Err(msg("err.bad_pid", &[])),
    };
    let now = current_name(pid);
    if now.is_none() && !alive(pid) {
        return Ok("gone");
    }
    // Prozess-IDs werden wiederverwendet: nur beenden, wenn dahinter noch dieselbe App steckt.
    if let Some(n) = &now {
        if !req.name.is_empty() && n.to_lowercase() != req.name.to_lowercase() {
            return Ok("changed");
        }
    }
    let why = protection(pid, now.as_deref().unwrap_or(&req.name), &own_pids());
    if !why.is_empty() {
        return Err(msg(&why.replace("protect.", "err.protected_"), &[]));
    }
    kill(pid, req)
}

#[cfg(windows)]
fn kill(pid: u32, req: &EndRequest) -> Result<&'static str, String> {
    if req.elevate {
        let ps = format!("Start-Process taskkill.exe -ArgumentList '/PID {pid} /F' -Verb RunAs -WindowStyle Hidden -Wait");
        let r = run("powershell.exe", &["-NoProfile", "-NonInteractive", "-Command", &ps], Duration::from_secs(120));
        let started = matches!(r, Ok((Some(0), _)));
        return Ok(if started && wait_gone(pid) { "ended" } else { "denied" });
    }
    let id = pid.to_string();
    let mut args = vec!["/PID", id.as_str()];
    if req.force {
        args.push("/F");
    }
    if text("taskkill", &args).is_err() && alive(pid) {
        return Ok(if req.force { "denied" } else { "running" });
    }
    Ok(if wait_gone(pid) { "ended" } else { "running" })
}

#[cfg(unix)]
fn kill(pid: u32, req: &EndRequest) -> Result<&'static str, String> {
    let signal = if req.force { libc::SIGKILL } else { libc::SIGTERM };
    // SAFETY: pid ist geprüft positiv und passt in pid_t.
    if unsafe { libc::kill(pid as libc::pid_t, signal) } != 0 {
        let e = io::Error::last_os_error();
        return match e.raw_os_error() {
            Some(libc::ESRCH) => Ok("gone"),
            Some(libc::EPERM) => Ok("denied"),
            _ => Err(e.to_string()),
        };
    }
    Ok(if wait_gone(pid) { "ended" } else { "running" })
}

// ---------- Scan ----------

fn probe(ip: IpAddr, port: u16, timeout: Duration) -> bool {
    // Ein lokaler Verbindungsversuch kann zufällig sich selbst treffen; das ist kein offener Port.
    TcpStream::connect_timeout(&SocketAddr::new(ip, port), timeout)
        .is_ok_and(|s| s.local_addr().is_ok_and(|a| a.port() != port))
}

/// Aus dem Finder gestartet darf ein Programm nur 256 Dateien offen halten; der Scan braucht mehr.
#[cfg(unix)]
fn raise_file_limit() {
    // SAFETY: lim ist eine gültige, vollständig initialisierte Struktur.
    unsafe {
        let mut lim = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
        if libc::getrlimit(libc::RLIMIT_NOFILE, &mut lim) == 0 && lim.rlim_cur < 4096 {
            lim.rlim_cur = lim.rlim_max.min(4096);
            libc::setrlimit(libc::RLIMIT_NOFILE, &lim);
        }
    }
}

#[derive(Debug, Default, Deserialize)]
pub struct ScanRequest {
    pub host: String,
    pub from: Option<i64>,
    pub to: Option<i64>,
    pub ports: Option<Vec<u16>>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ScanProgress {
    pub done: usize,
    pub total: usize,
    pub at: u16,
    pub open: Vec<u16>,
}

#[derive(Debug, Serialize)]
pub struct ScanResult {
    pub open: Vec<u16>,
    pub done: usize,
    pub total: usize,
    pub local: bool,
    pub address: String,
    pub aborted: bool,
}

pub fn scan(req: &ScanRequest, on_update: &(dyn Fn(ScanProgress) + Sync), cancel: &AtomicBool) -> Result<ScanResult, String> {
    let host = req.host.trim();
    if host.is_empty() || host.len() > 253 || !host.chars().all(|c| c.is_ascii_alphanumeric() || ".:_-".contains(c)) {
        return Err(msg("err.bad_host", &[]));
    }
    let list: Vec<u16> = match (&req.ports, req.from, req.to) {
        (Some(p), _, _) => p.clone(),
        (None, Some(from), Some(to)) if from >= 1 && to <= 65535 && from <= to => (from as u16..=to as u16).collect(),
        _ => return Err(msg("err.bad_range", &[])),
    };
    let local = ["localhost", "127.0.0.1", "::1"].iter().any(|h| host.eq_ignore_ascii_case(h));
    let targets: Vec<IpAddr> = if host.eq_ignore_ascii_case("localhost") {
        vec![[127, 0, 0, 1].into(), std::net::Ipv6Addr::LOCALHOST.into()]
    } else {
        let found = (host, 0).to_socket_addrs().ok().and_then(|mut a| a.next());
        vec![found.ok_or_else(|| msg("err.host_not_found", &[host]))?.ip()]
    };
    #[cfg(unix)]
    raise_file_limit();
    let timeout = Duration::from_millis(if local { 400 } else { 1000 });
    let next = AtomicUsize::new(0);
    // (geprüft, offen, letzte Meldung)
    let state = Mutex::new((0usize, Vec::<u16>::new(), None::<Instant>));
    let worker = || {
        while !cancel.load(Ordering::Relaxed) {
            let Some(&port) = list.get(next.fetch_add(1, Ordering::Relaxed)) else { break };
            let hit = targets.iter().any(|&ip| probe(ip, port, timeout));
            let mut s = state.lock().unwrap_or_else(|e| e.into_inner());
            s.0 += 1;
            if hit {
                s.1.push(port);
            }
            if hit || s.2.is_none_or(|t| t.elapsed() > Duration::from_millis(120)) {
                s.2 = Some(Instant::now());
                on_update(ScanProgress { done: s.0, total: list.len(), at: port, open: s.1.clone() });
            }
        }
    };
    thread::scope(|scope| {
        for _ in 0..200.min(list.len()) {
            // Scheitert das Starten weiterer Threads, arbeiten die vorhandenen weiter.
            if thread::Builder::new().stack_size(256 * 1024).spawn_scoped(scope, worker).is_err() {
                break;
            }
        }
    });
    let (done, mut open, _) = state.into_inner().unwrap_or_else(|e| e.into_inner());
    open.sort_unstable();
    Ok(ScanResult {
        open,
        done,
        total: list.len(),
        local,
        address: targets[0].to_string(),
        aborted: cancel.load(Ordering::Relaxed),
    })
}
