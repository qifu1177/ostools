use harbormaster::api;
use harbormaster::archive::{self, Archived};
use harbormaster::{docx, docx_edit};
use harbormaster::{xlsx, xlsx_edit};
use harbormaster::pptx;
use harbormaster::files::{self, Clash, Conflict, Mode, TransferRequest, TransferResult};
use harbormaster::net::{self, EndRequest, ScanRequest};
use harbormaster::git::{self, Action, ResetMode, Target};
use harbormaster::postgres;
use harbormaster::preview;
use harbormaster::secrets;
use harbormaster::sqlite;
use harbormaster::term;
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

/// Temporärer Ordner mit den Unterordnern a und b; räumt sich selbst auf.
struct Tmp(PathBuf);
impl Tmp {
    fn new() -> Self {
        static N: AtomicUsize = AtomicUsize::new(0);
        let d = std::env::temp_dir().join(format!("hm-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
        fs::create_dir_all(d.join("a")).unwrap();
        fs::create_dir_all(d.join("b")).unwrap();
        Tmp(d)
    }
    fn p(&self, rel: &str) -> PathBuf {
        self.0.join(rel)
    }
    fn s(&self, rel: &str) -> String {
        self.p(rel).to_string_lossy().into_owned()
    }
    fn read(&self, rel: &str) -> String {
        fs::read_to_string(self.p(rel)).unwrap()
    }
}
impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn run(source: String, dest: String, mode: Mode, conflict: Conflict, cancel: &AtomicBool) -> TransferResult {
    files::transfer(&TransferRequest { sources: vec![source], dest, mode, conflict }, &|_| {}, cancel).unwrap()
}
fn t(source: String, dest: String, mode: Mode, conflict: Conflict) -> TransferResult {
    run(source, dest, mode, conflict, &AtomicBool::new(false))
}

#[test]
fn netstat_deutsches_windows() {
    let r = net::parse_netstat(
        "
Aktive Verbindungen

  Proto  Lokale Adresse         Remoteadresse          Status           PID
  TCP    0.0.0.0:135            0.0.0.0:0              ABH\u{99}REN         1044
  TCP    127.0.0.1:5000         127.0.0.1:61234        HERGESTELLT     9001
  TCP    [::1]:3000             [::]:0                 ABH\u{99}REN         42
  TCP    10.0.0.5:50000         1.2.3.4:443            SCHLIESSEN_WARTEN 77
  UDP    [fe80::1%12]:1900      *:*                                    3820
",
    );
    let got: Vec<_> = r.iter().map(|x| (x.port, x.pid, x.listening)).collect();
    assert_eq!(got, [(135, 1044, true), (5000, 9001, false), (3000, 42, true), (50000, 77, false), (1900, 3820, true)]);
    assert_eq!(r[1].state, "state.established");
    assert_eq!(r[2].addr, "::1");
    assert_eq!(r[4].addr, "fe80::1");
}

#[test]
fn lsof_ausgabe() {
    let r = net::parse_lsof("p42\nf3\nPTCP\nn*:3000\nTST=LISTEN\nf4\nPTCP\nn[::1]:5000->[::1]:6000\nTST=ESTABLISHED\nf5\nPUDP\nn*:*\n");
    assert_eq!(r.len(), 2);
    assert_eq!((r[0].pid, r[0].port, r[0].listening, r[0].addr.as_str()), (42, 3000, true, "*"));
    assert_eq!((r[1].port, r[1].remote.as_str(), r[1].state.as_str()), (5000, "[::1]:6000", "state.established"));
}

/// Kein echter Test: dient den Prozess-Tests als Gegenüber.
#[test]
fn hilfsprozess() {
    let Ok(kind) = std::env::var("HM_HELPER") else { return };
    #[cfg(unix)]
    if kind == "stur" {
        // SAFETY: SIG_IGN ist ein gültiger Handler.
        unsafe { libc::signal(libc::SIGTERM, libc::SIG_IGN) };
    }
    let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    println!("PORT={}", server.local_addr().unwrap().port());
    for c in server.incoming() {
        drop(c);
    }
}

fn helper(kind: &str) -> (u32, u16) {
    let mut c = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "hilfsprozess", "--nocapture"])
        .env("HM_HELPER", kind)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let pid = c.id();
    let mut lines = BufReader::new(c.stdout.take().unwrap()).lines();
    let port = loop {
        let line = lines.next().unwrap().unwrap();
        if let Some(i) = line.find("PORT=") {
            break line[i + 5..].trim().parse().unwrap();
        }
    };
    // Sofort einsammeln, sonst bliebe der beendete Prozess als Zombie „lebendig“
    std::thread::spawn(move || {
        let _ = c.wait();
        drop(lines);
    });
    (pid, port)
}

fn end(pid: u32, name: &str, force: bool) -> Result<&'static str, String> {
    net::end_process(&EndRequest { pid: pid.into(), name: name.into(), force, elevate: false })
}

#[test]
fn port_finden_scannen_beenden() {
    let (pid, port) = helper("normal");
    let row = net::list_ports().unwrap().into_iter().find(|x| x.port == port).expect("Port fehlt in der Liste");
    assert_eq!(row.pid, pid);
    assert!(!row.app.is_empty());
    assert_eq!(row.protected, "");
    let req = ScanRequest { host: "localhost".into(), from: Some(port.into()), to: Some(port.into()), ports: None };
    assert_eq!(net::scan(&req, &|_| {}, &AtomicBool::new(false)).unwrap().open, [port]);
    assert_eq!(end(pid, "andere.exe", false), Ok("changed"));
    // Windows kann Konsolenprozesse nur erzwungen beenden
    assert_eq!(end(pid, &row.app, cfg!(windows)), Ok("ended"));
    assert!(end(std::process::id(), "", false).is_err());
    assert!(net::end_process(&EndRequest { pid: -1, ..Default::default() }).is_err());
}

#[cfg(unix)]
#[test]
fn sigterm_ignoriert_braucht_sofort_beenden() {
    let (pid, _) = helper("stur");
    assert_eq!(end(pid, "", false), Ok("running"));
    assert_eq!(end(pid, "", true), Ok("ended"));
}

#[test]
fn scan_lehnt_ungueltige_eingaben_ab() {
    for (host, from, to) in [("a b", 1, 2), ("localhost", 9, 2), ("localhost", 0, 2), ("localhost", 1, 70000)] {
        let req = ScanRequest { host: host.into(), from: Some(from), to: Some(to), ports: None };
        assert!(net::scan(&req, &|_| {}, &AtomicBool::new(false)).is_err(), "{host} {from} {to}");
    }
}

#[test]
fn kopieren_konflikte_zusammenfuehren() {
    let d = Tmp::new();
    fs::create_dir_all(d.p("a/o/u")).unwrap();
    fs::write(d.p("a/o/x.txt"), "neu").unwrap();
    fs::write(d.p("a/o/u/y.txt"), "y").unwrap();
    assert!(t(d.s("a/o"), d.s("b"), Mode::Copy, Conflict::Skip).errors.is_empty());
    assert_eq!(d.read("b/o/u/y.txt"), "y");
    fs::write(d.p("b/o/x.txt"), "alt").unwrap();
    fs::write(d.p("b/o/extra"), "e").unwrap();
    assert_eq!(files::conflicts(&[d.s("a/o")], &d.s("b")).unwrap(), [Clash { name: "o".into(), dir: true }]);
    t(d.s("a/o"), d.s("b"), Mode::Copy, Conflict::Skip);
    assert_eq!(d.read("b/o/x.txt"), "alt");
    t(d.s("a/o"), d.s("b"), Mode::Copy, Conflict::Rename);
    assert!(d.p("b/o (2)/x.txt").exists());
    t(d.s("a/o"), d.s("b"), Mode::Copy, Conflict::Overwrite);
    assert_eq!(d.read("b/o/x.txt"), "neu");
    assert!(d.p("b/o/extra").exists());
    t(d.s("a/o/x.txt"), d.s("a/o"), Mode::Copy, Conflict::Skip);
    assert!(d.p("a/o/x (2).txt").exists());
}

#[test]
fn verschieben_uebersprungenes_bleibt_ordner_nie_in_sich_selbst() {
    let d = Tmp::new();
    fs::create_dir(d.p("a/o")).unwrap();
    fs::create_dir(d.p("b/o")).unwrap();
    for (p, v) in [("a/o/1", "neu"), ("a/o/2", "2"), ("b/o/1", "alt")] {
        fs::write(d.p(p), v).unwrap();
    }
    assert_eq!(t(d.s("a/o"), d.s("b"), Mode::Move, Conflict::Skip).skipped, 1);
    assert_eq!(d.read("a/o/1"), "neu");
    assert_eq!(d.read("b/o/1"), "alt");
    assert!(!d.p("a/o/2").exists());
    t(d.s("a/o"), d.s("b"), Mode::Move, Conflict::Overwrite);
    assert!(!d.p("a/o").exists());
    assert_eq!(d.read("b/o/1"), "neu");
    fs::create_dir(d.p("b/o/tief")).unwrap();
    assert_eq!(t(d.s("b/o"), d.s("b/o/tief"), Mode::Move, Conflict::Skip).errors.len(), 1);
    assert!(d.p("b/o/1").exists());
}

#[cfg(target_os = "linux")]
#[test]
fn verschieben_ueber_laufwerksgrenzen() {
    use std::os::unix::fs::MetadataExt;
    let d = Tmp::new();
    let other = PathBuf::from(format!("/dev/shm/hm-{}", std::process::id()));
    fs::create_dir_all(&other).unwrap();
    if fs::metadata(&d.0).unwrap().dev() != fs::metadata(&other).unwrap().dev() {
        fs::create_dir(d.p("a/o")).unwrap();
        fs::write(d.p("a/o/g"), vec![7; 20 << 20]).unwrap();
        let r = t(d.s("a/o"), other.to_string_lossy().into_owned(), Mode::Move, Conflict::Skip);
        assert!(r.errors.is_empty());
        assert_eq!(fs::metadata(other.join("o/g")).unwrap().len(), 20 << 20);
        assert!(!d.p("a/o").exists());
    }
    fs::remove_dir_all(other).unwrap();
}

#[test]
fn abbruch_laesst_vorhandene_datei_heil() {
    let d = Tmp::new();
    fs::write(d.p("a/g"), vec![0; 200 << 20]).unwrap();
    fs::write(d.p("b/g"), "alt").unwrap();
    let cancel = AtomicBool::new(false);
    let finished = AtomicBool::new(false);
    let r = std::thread::scope(|s| {
        s.spawn(|| {
            while !finished.load(Ordering::Relaxed) {
                if fs::read_dir(d.p("b")).unwrap().flatten().any(|e| e.file_name().to_string_lossy().ends_with(".teil")) {
                    cancel.store(true, Ordering::Relaxed);
                    break;
                }
                std::thread::yield_now();
            }
        });
        let r = run(d.s("a/g"), d.s("b"), Mode::Copy, Conflict::Overwrite, &cancel);
        finished.store(true, Ordering::Relaxed);
        r
    });
    assert!(r.aborted);
    assert!(r.errors.is_empty());
    assert_eq!(d.read("b/g"), "alt");
    assert_eq!(fs::read_dir(d.p("b")).unwrap().count(), 1);
}

#[test]
fn umbenennen_ueberschreibt_nichts() {
    let d = Tmp::new();
    assert!(files::rename(&d.s("a"), "b").is_err());
    assert!(files::rename(&d.s("a"), "x/y").is_err());
    assert_eq!(files::rename(&d.s("a"), "c").unwrap(), "c");
}

#[test]
fn auflisten_und_pfade() {
    let d = Tmp::new();
    fs::write(d.p(".versteckt"), "123").unwrap();
    let l = files::list(&d.s("a/..")).unwrap();
    assert_eq!(l.path, d.0.to_string_lossy());
    assert_eq!(l.entries.len(), 3);
    let f = l.entries.iter().find(|e| e.name == ".versteckt").unwrap();
    assert!(f.hidden && !f.dir && f.size == 3 && f.mtime > 0.0);
    assert_eq!(l.crumbs.last().unwrap().path, l.path);
    assert!(files::normalize("relativ/pfad").is_err());
}

#[test]
fn vorschau_speichert_mit_crlf_und_erkennt_fremde_aenderungen() {
    let t = Tmp::new();
    let f = t.s("a/x.txt");
    fs::write(&f, "eins\r\nzwei\r\n").unwrap();
    let read = preview::read_text(&f).unwrap();
    assert_eq!((read.text.as_str(), read.crlf), ("eins\nzwei\n", true));
    let saved = preview::write_text(&f, "drei\n", read.crlf, Some(read.mtime)).unwrap();
    assert_eq!((t.read("a/x.txt").as_str(), saved.size), ("drei\r\n", 6));
    let stale = preview::write_text(&f, "vier", false, Some(saved.mtime - 5000.0));
    assert_eq!(stale.unwrap_err(), "err.changed_on_disk");
    assert_eq!(t.read("a/x.txt"), "drei\r\n");
    preview::write_text(&f, "vier", false, None).unwrap();
    assert_eq!(t.read("a/x.txt"), "vier");
    assert_eq!(fs::read_dir(t.p("a")).unwrap().count(), 1, "keine Zwischendatei übrig");
}

#[test]
fn vorschau_lehnt_binaere_grosse_und_schreibgeschuetzte_dateien_ab() {
    let t = Tmp::new();
    fs::write(t.p("a/bin"), [1u8, 0, 2]).unwrap();
    fs::write(t.p("a/latin1"), [0xe4u8]).unwrap();
    fs::write(t.p("a/gross"), vec![b'x'; preview::MAX_TEXT as usize + 1]).unwrap();
    assert_eq!(preview::read_text(&t.s("a/bin")).unwrap_err(), "err.not_text");
    assert_eq!(preview::read_text(&t.s("a/latin1")).unwrap_err(), "err.not_text");
    assert_eq!(preview::read_text(&t.s("a/gross")).unwrap_err(), "err.too_big");
    assert!(preview::write_text(&t.s("a/fehlt"), "x", false, None).is_err());
    fs::write(t.p("a/fest"), "alt").unwrap();
    let mut perms = fs::metadata(t.p("a/fest")).unwrap().permissions();
    perms.set_readonly(true);
    fs::set_permissions(t.p("a/fest"), perms).unwrap();
    assert_eq!(preview::write_text(&t.s("a/fest"), "neu", false, None).unwrap_err(), "err.read_only");
    assert_eq!(t.read("a/fest"), "alt");
}

#[cfg(unix)]
#[test]
fn vorschau_behaelt_verknuepfung_und_rechte() {
    use std::os::unix::fs::{symlink, PermissionsExt};
    let t = Tmp::new();
    fs::write(t.p("a/skript"), "alt").unwrap();
    fs::set_permissions(t.p("a/skript"), fs::Permissions::from_mode(0o750)).unwrap();
    symlink(t.p("a/skript"), t.p("b/link")).unwrap();
    preview::write_text(&t.s("b/link"), "neu", false, None).unwrap();
    assert!(fs::symlink_metadata(t.p("b/link")).unwrap().is_symlink());
    assert_eq!(t.read("a/skript"), "neu");
    assert_eq!(fs::metadata(t.p("a/skript")).unwrap().permissions().mode() & 0o777, 0o750);
}

#[test]
fn markdown_schleust_kein_html_ein() {
    let html = preview::markdown("# Titel\n\n<script>x()</script>\n\n<img src=x onerror=y>\n\n[a](javascript:alert(1)) [b](https://example.org)\n");
    assert!(html.contains("<h1>Titel</h1>"));
    assert!(!html.contains("<script") && !html.contains("<img") && !html.contains("javascript:"));
    assert!(html.contains("https://example.org"));
}

#[cfg(unix)]
#[test]
fn terminal_startet_im_ordner_und_endet() {
    use std::sync::mpsc;
    use std::time::Duration;
    let tmp = Tmp::new();
    let (tx, rx) = mpsc::channel::<Option<Vec<u8>>>();
    let done = tx.clone();
    let s = term::Session::open(&tmp.s("a"), 200, 24, move |b| drop(tx.send(Some(b.to_vec()))), move || drop(done.send(None))).unwrap();
    s.resize(100, 30).unwrap();
    s.write("echo hm-$((6*7)); pwd; exit\n");
    let mut out = Vec::new();
    while let Some(b) = rx.recv_timeout(Duration::from_secs(20)).expect("Shell endet nicht") {
        out.extend(b);
    }
    let out = String::from_utf8_lossy(&out);
    assert!(out.contains("hm-42"), "{out}");
    assert!(out.contains(tmp.0.file_name().unwrap().to_str().unwrap()), "{out}");
}

#[cfg(unix)]
#[test]
fn terminal_verwerfen_beendet_die_shell() {
    use std::sync::mpsc;
    let tmp = Tmp::new();
    let (tx, rx) = mpsc::channel();
    let s = term::Session::open(&tmp.s("a"), 80, 24, |_| {}, move || { let _ = tx.send(()); }).unwrap();
    drop(s);
    rx.recv_timeout(std::time::Duration::from_secs(20)).expect("Shell läuft weiter");
}

#[test]
fn terminal_lehnt_fehlenden_ordner_ab() {
    let tmp = Tmp::new();
    assert!(term::Session::open(&tmp.s("fehlt"), 80, 24, |_| {}, || {}).is_err());
    assert!(term::Session::open(".", 80, 24, |_| {}, || {}).is_err());
}

#[test]
fn suche_findet_dateien_und_ordner_in_unterordnern() {
    let tmp = Tmp::new();
    fs::create_dir_all(tmp.p("a/Bericht/tief")).unwrap();
    fs::create_dir_all(tmp.p("a/.geheim")).unwrap();
    fs::write(tmp.p("a/Bericht/tief/bericht.txt"), "x").unwrap();
    fs::write(tmp.p("a/.geheim/bericht.log"), "x").unwrap();
    fs::write(tmp.p("a/anderes.txt"), "x").unwrap();
    let find = |query: &str, hidden| files::search(&tmp.s("a"), query, false, false, hidden, &|_| {}, &AtomicBool::new(false)).unwrap();
    let names = |query: &str, hidden| {
        let mut n: Vec<String> = find(query, hidden).entries.into_iter().map(|e| e.name.replace('\\', "/")).collect();
        n.sort();
        n
    };
    assert_eq!(names("BERICHT", false), ["Bericht", "Bericht/tief/bericht.txt"]);
    assert_eq!(names("bericht", true), [".geheim/bericht.log", "Bericht", "Bericht/tief/bericht.txt"]);
    assert!(names("  ", true).is_empty());
    assert!(files::search(&tmp.s("a"), "bericht", false, false, true, &|_| {}, &AtomicBool::new(true)).unwrap().entries.is_empty());
    assert!(files::search(&tmp.s("fehlt"), "x", false, false, true, &|_| {}, &AtomicBool::new(false)).is_err());
}

#[test]
fn suche_versteht_platzhalter() {
    let tmp = Tmp::new();
    fs::create_dir_all(tmp.p("a/sub.txt.d")).unwrap();
    for f in ["a/eins.TXT", "a/sub.txt.d/zwei.txt", "a/drei.txt.bak", "a/bild1.png", "a/bild12.png", "a/übel.md"] {
        fs::write(tmp.p(f), "").unwrap();
    }
    let names = |query: &str| {
        let r = files::search(&tmp.s("a"), query, false, false, false, &|_| {}, &AtomicBool::new(false)).unwrap();
        let mut n: Vec<String> = r.entries.into_iter().map(|e| e.name.replace('\\', "/")).collect();
        n.sort();
        n
    };
    assert_eq!(names("*.txt"), ["eins.TXT", "sub.txt.d/zwei.txt"]);
    assert_eq!(names("bild?.png"), ["bild1.png"]);
    assert_eq!(names("b*1*.PNG"), ["bild1.png", "bild12.png"]);
    assert_eq!(names("?bel.*"), ["übel.md"]);
    assert_eq!(names("drei*"), ["drei.txt.bak"]);
    assert!(names("eins?.txt").is_empty());
}

#[test]
fn suche_versteht_regex() {
    let tmp = Tmp::new();
    fs::create_dir_all(tmp.p("a/sub")).unwrap();
    for f in ["a/IMG_001.jpg", "a/sub/img_22.png", "a/notiz (1).txt", "a/übel.md"] {
        fs::write(tmp.p(f), "").unwrap();
    }
    let find = |query: &str| files::search(&tmp.s("a"), query, true, false, false, &|_| {}, &AtomicBool::new(false));
    let names = |query: &str| {
        let mut n: Vec<String> = find(query).unwrap().entries.into_iter().map(|e| e.name.replace('\\', "/")).collect();
        n.sort();
        n
    };
    // Ohne Anker genügt ein Teil des Namens, Groß-/Kleinschreibung zählt nicht.
    assert_eq!(names(r"img_\d+"), ["IMG_001.jpg", "sub/img_22.png"]);
    assert_eq!(names(r"^img_\d{2}\.png$"), ["sub/img_22.png"]);
    assert_eq!(names(r"\S \(\d\)"), ["notiz (1).txt"]);
    assert_eq!(names("^Ü"), ["übel.md"]);
    assert!(names("").is_empty());
    assert_eq!(find("(").unwrap_err(), "err.regex");
    // Ohne den Schalter bleibt alles wörtlich.
    assert!(files::search(&tmp.s("a"), r"img_\d+", false, false, false, &|_| {}, &AtomicBool::new(false)).unwrap().entries.is_empty());
}

#[test]
fn suche_findet_text_in_dateien() {
    let tmp = Tmp::new();
    fs::create_dir_all(tmp.p("a/sub/Nadel")).unwrap();
    fs::create_dir_all(tmp.p("a/.geheim")).unwrap();
    fs::write(tmp.p("a/eins.txt"), "\u{feff}Nadel am Anfang\r\n").unwrap();
    fs::write(tmp.p("a/sub/zwei.md"), format!("nichts\n{}die NADEL 42 im Heu\n", "ü".repeat(50))).unwrap();
    fs::write(tmp.p("a/nadel.txt"), "nur der Name passt").unwrap();
    fs::write(tmp.p("a/stern.txt"), "a*b?").unwrap();
    fs::write(tmp.p("a/binaer.bin"), b"Nadel\0").unwrap();
    fs::write(tmp.p("a/latin1.txt"), b"\xfcber der Nadel").unwrap();
    fs::write(tmp.p("a/.geheim/drei.txt"), "Nadel").unwrap();
    let mut big = vec![b' '; files::SEARCH_MAX_FILE as usize];
    big.extend_from_slice(b"Nadel");
    fs::write(tmp.p("a/gross.txt"), big).unwrap();
    let find = |query: &str, regex, hidden| {
        let mut r = files::search(&tmp.s("a"), query, regex, true, hidden, &|_| {}, &AtomicBool::new(false)).unwrap().entries;
        r.sort_by(|a, b| a.name.cmp(&b.name));
        r.into_iter().map(|e| (e.name.replace('\\', "/"), e.excerpt.unwrap())).collect::<Vec<_>>()
    };
    let names = |query: &str, regex, hidden| find(query, regex, hidden).into_iter().map(|x| x.0).collect::<Vec<_>>();
    let hits = find("nadel", false, false);
    assert_eq!(names("nadel", false, false), ["eins.txt", "latin1.txt", "sub/zwei.md"]);
    assert_eq!(hits[0].1, "1: Nadel am Anfang");
    assert_eq!(hits[2].1, format!("2: …{}die NADEL 42 im Heu", "ü".repeat(26)));
    assert_eq!(names("nadel", false, true), [".geheim/drei.txt", "eins.txt", "latin1.txt", "sub/zwei.md"]);
    assert_eq!(names(r"nadel \d+", true, false), ["sub/zwei.md"]);
    assert_eq!(names("^nadel", true, false), ["eins.txt"]);
    assert_eq!(names("a*b?", false, false), ["stern.txt"]);
    assert_eq!(files::search(&tmp.s("a"), "(", true, true, false, &|_| {}, &AtomicBool::new(false)).unwrap_err(), "err.regex");
}

#[test]
fn suche_meldet_treffer_schon_waehrenddessen() {
    let tmp = Tmp::new();
    for i in 0..3 {
        fs::write(tmp.p(&format!("a/treffer{i}")), "").unwrap();
    }
    let batches = std::cell::RefCell::new(Vec::new());
    let on_hits = |f: files::Found| batches.borrow_mut().push(f.entries);
    let r = files::search(&tmp.s("a"), "treffer", false, false, false, &on_hits, &AtomicBool::new(false)).unwrap();
    let sent: Vec<String> = batches.into_inner().into_iter().flatten().map(|e| e.name).collect();
    let all: Vec<String> = r.entries.into_iter().map(|e| e.name).collect();
    // Der erste Treffer kommt sofort, nichts doppelt, und das Ergebnis bleibt vollständig.
    assert!(!sent.is_empty());
    assert_eq!(sent[..], all[..sent.len()]);
    assert_eq!(all.len(), 3);
}

#[test]
fn suche_begrenzt_die_treffer() {
    let tmp = Tmp::new();
    for i in 0..=files::SEARCH_LIMIT {
        fs::write(tmp.p(&format!("a/treffer{i}")), "").unwrap();
    }
    let r = files::search(&tmp.s("a"), "treffer", false, false, false, &|_| {}, &AtomicBool::new(false)).unwrap();
    assert_eq!((r.entries.len(), r.truncated), (files::SEARCH_LIMIT, true));
}

#[cfg(unix)]
#[test]
fn suche_folgt_keinen_verknuepften_ordnern() {
    let tmp = Tmp::new();
    std::os::unix::fs::symlink(tmp.p("a"), tmp.p("a/schleife")).unwrap();
    let r = files::search(&tmp.s("a"), "schleife", false, false, false, &|_| {}, &AtomicBool::new(false)).unwrap();
    assert_eq!(r.entries.len(), 1);
}

#[test]
fn neue_datei_ueberschreibt_nichts() {
    let dir = std::env::temp_dir().join(format!("harbormaster-mkfile-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir(&dir).unwrap();
    let d = dir.to_string_lossy().into_owned();
    assert_eq!(files::mkfile(&d, " notiz.txt ").unwrap(), "notiz.txt");
    assert_eq!(fs::read(dir.join("notiz.txt")).unwrap(), b"");
    fs::write(dir.join("notiz.txt"), "Inhalt").unwrap();
    assert!(files::mkfile(&d, "notiz.txt").unwrap_err().contains("io.exists"));
    assert_eq!(fs::read_to_string(dir.join("notiz.txt")).unwrap(), "Inhalt");
    assert!(files::mkfile(&d, "a/b").is_err());
    assert!(files::mkfile(&d, "  ").is_err());
    fs::remove_dir_all(&dir).unwrap();
}

/// Leeres Repository in a/, unabhängig von den Einstellungen des Rechners.
fn repo(tmp: &Tmp) -> String {
    let dir = tmp.s("a");
    for args in [
        &["init", "-q", "-b", "main"][..],
        &["config", "user.name", "Test"],
        &["config", "user.email", "test@example.org"],
        &["config", "commit.gpgsign", "false"],
        &["config", "core.autocrlf", "false"],
        &["config", "core.hooksPath", "keine-hooks"],
    ] {
        assert!(Command::new("git").current_dir(&dir).args(args).status().unwrap().success());
    }
    dir
}
fn commit(dir: &str, message: &str) {
    git::act(dir, &Action::Commit { message: message.into(), amend: false }).unwrap();
}
fn stage(dir: &str, paths: &[&str]) {
    git::act(dir, &Action::Stage { paths: paths.iter().map(|p| p.to_string()).collect() }).unwrap();
}
fn codes(dir: &str) -> Vec<(String, char, char)> {
    git::load(dir).unwrap().status.into_iter().map(|c| (c.path, c.index, c.work)).collect()
}

#[test]
fn git_status_mit_umbenennung() {
    let list = git::parse_status("R  neu.txt\0alt.txt\0 M a b.txt\0?? x\0");
    let got: Vec<_> = list.iter().map(|c| (c.path.as_str(), c.from.as_deref(), c.index, c.work)).collect();
    assert_eq!(got, [("neu.txt", Some("alt.txt"), 'R', ' '), ("a b.txt", None, ' ', 'M'), ("x", None, '?', '?')]);
}

#[test]
fn git_vormerken_committen_und_verlauf() {
    let tmp = Tmp::new();
    let dir = repo(&tmp);
    // Ohne ersten Commit
    fs::write(tmp.p("a/eins.txt"), "eins\n").unwrap();
    fs::write(tmp.p("a/*.txt"), "stern\n").ok();
    let empty = git::load(&dir).unwrap();
    assert_eq!((empty.branch.as_str(), empty.head.as_str(), empty.commits.len()), ("main", "", 0));
    assert!(git::diff(&dir, &Target::Work { path: "eins.txt".into(), untracked: true }).unwrap().contains("+eins"));
    stage(&dir, &["eins.txt"]);
    git::act(&dir, &Action::Unstage { paths: vec!["eins.txt".into()] }).unwrap();
    assert!(codes(&dir).contains(&("eins.txt".into(), '?', '?')));
    stage(&dir, &["eins.txt"]);
    commit(&dir, "erster\n\nmit Text");

    let first = git::load(&dir).unwrap().head;
    let d = git::details(&dir, &first).unwrap();
    assert_eq!((d.message.as_str(), d.parents.len(), d.files.len()), ("erster\n\nmit Text", 0, 1));
    let target = Target::Commit { hash: first.clone(), path: "eins.txt".into(), from: None };
    assert!(git::diff(&dir, &target).unwrap().contains("+eins"));

    fs::rename(tmp.p("a/eins.txt"), tmp.p("a/zwei.txt")).unwrap();
    stage(&dir, &["eins.txt", "zwei.txt"]);
    let diff = git::diff(&dir, &Target::Index { path: "zwei.txt".into(), from: Some("eins.txt".into()) }).unwrap();
    assert!(diff.contains("rename from eins.txt"), "{diff}");
    commit(&dir, "zweiter");
    let r = git::load(&dir).unwrap();
    assert_eq!(r.commits.iter().map(|c| c.subject.as_str()).collect::<Vec<_>>(), ["zweiter", "erster"]);
    assert_eq!(r.commits[0].parents, [first]);
    let d = git::details(&dir, &r.head).unwrap();
    assert_eq!((d.files[0].index, d.files[0].from.as_deref(), d.files[0].path.as_str()), ('R', Some("eins.txt"), "zwei.txt"));
}

#[test]
fn git_zweige_stash_und_push() {
    let tmp = Tmp::new();
    let dir = repo(&tmp);
    fs::write(tmp.p("a/f"), "1\n").unwrap();
    stage(&dir, &["f"]);
    commit(&dir, "start");
    let head = git::load(&dir).unwrap().head;
    git::act(&dir, &Action::Branch { name: "neu".into(), at: head }).unwrap();
    assert_eq!(git::load(&dir).unwrap().branch, "neu");
    // Ein nicht zusammengeführter Zweig wird trotzdem gelöscht.
    fs::write(tmp.p("a/f"), "nur neu\n").unwrap();
    stage(&dir, &["f"]);
    commit(&dir, "nur auf neu");
    git::act(&dir, &Action::Checkout { name: "main".into() }).unwrap();
    git::act(&dir, &Action::DeleteBranch { names: vec!["neu".into()] }).unwrap();

    // Mehrere auf einmal; der ausgecheckte bleibt und wird gemeldet, die übrigen verschwinden.
    let at = git::load(&dir).unwrap().head;
    for name in ["x", "y"] {
        git::act(&dir, &Action::Branch { name: name.into(), at: at.clone() }).unwrap();
    }
    git::act(&dir, &Action::Checkout { name: "main".into() }).unwrap();
    let names = vec!["x".into(), "main".into(), "y".into()];
    assert!(git::act(&dir, &Action::DeleteBranch { names }).unwrap_err().starts_with("err.git"));
    let left: Vec<_> = git::load(&dir).unwrap().refs.into_iter().filter(|r| r.kind == "head").map(|r| r.name).collect();
    assert_eq!(left, ["main"]);

    fs::write(tmp.p("a/f"), "2\n").unwrap();
    fs::create_dir(tmp.p("a/neu")).unwrap();
    fs::write(tmp.p("a/neu/u"), "u\n").unwrap();
    assert!(git::diff(&dir, &Target::Work { path: "f".into(), untracked: false }).unwrap().contains("+2"));
    git::act(&dir, &Action::Stash).unwrap();
    let r = git::load(&dir).unwrap();
    assert_eq!((r.status.len(), r.stashes.len(), r.commits.len()), (0, 1, 1));
    assert!(!tmp.p("a/neu/u").exists());
    assert_eq!(git::details(&dir, &r.stashes[0].hash).unwrap().files[0].path, "f");
    git::act(&dir, &Action::StashPop { name: r.stashes[0].name.clone() }).unwrap();
    assert_eq!(tmp.read("a/f"), "2\n");

    assert!(git::act(&dir, &Action::Push).unwrap_err().starts_with("err.git_noremote"));
    let bare = tmp.s("b");
    for args in [&["init", "-q", "--bare", &bare][..], &["remote", "add", "origin", &bare]] {
        assert!(Command::new("git").current_dir(&dir).args(args).status().unwrap().success());
    }
    git::act(&dir, &Action::Push).unwrap();
    let r = git::load(&dir).unwrap();
    assert_eq!((r.upstream.as_str(), r.ahead, r.behind), ("origin/main", 0, 0));
    assert!(r.refs.iter().any(|x| x.kind == "remote" && x.name == "origin/main"));
}

#[test]
fn git_lehnt_fremde_ordner_und_optionen_ab() {
    let tmp = Tmp::new();
    assert!(git::load("relativ").unwrap_err().starts_with("err.git_dir"));
    // b liegt in keinem Repository, sofern das Temp-Verzeichnis keines ist.
    assert!(git::load(&tmp.s("b")).unwrap_err().starts_with("err.git_norepo"));
    let dir = repo(&tmp);
    for action in [
        Action::Checkout { name: "--force".into() },
        Action::DeleteBranch { names: vec!["ok".into(), "-D".into()] },
        Action::Branch { name: "x".into(), at: "--orphan".into() },
        Action::StashDrop { name: "".into() },
    ] {
        assert!(git::act(&dir, &action).unwrap_err().starts_with("err.git_name"), "{action:?}");
    }
    assert!(git::details(&dir, "--output=x").unwrap_err().starts_with("err.git_name"));
}

/// main und neu ändern dieselbe Zeile unterschiedlich; ausgecheckt ist main.
fn diverged(tmp: &Tmp) -> String {
    let dir = repo(tmp);
    let write = |text: &str| {
        fs::write(tmp.p("a/f"), text).unwrap();
        stage(&dir, &["f"]);
        commit(&dir, text.trim());
    };
    write("1\n");
    let head = git::load(&dir).unwrap().head;
    git::act(&dir, &Action::Branch { name: "neu".into(), at: head }).unwrap();
    write("2\n");
    git::act(&dir, &Action::Checkout { name: "main".into() }).unwrap();
    write("3\n");
    dir
}

fn resolve(tmp: &Tmp, dir: &str) {
    fs::write(tmp.p("a/f"), "23\n").unwrap();
    stage(dir, &["f"]);
    git::act(dir, &Action::Continue).unwrap();
}

#[test]
fn git_merge_mit_konflikt() {
    let tmp = Tmp::new();
    let dir = diverged(&tmp);
    let merge = Action::Merge { name: "neu".into() };
    assert!(git::act(&dir, &merge).is_err());
    assert_eq!(git::load(&dir).unwrap().operation, Some("merge"));
    assert!(codes(&dir).contains(&("f".into(), 'U', 'U')));
    git::act(&dir, &Action::Abort).unwrap();
    assert_eq!((git::load(&dir).unwrap().operation, tmp.read("a/f").as_str()), (None, "3\n"));

    assert!(git::act(&dir, &merge).is_err());
    resolve(&tmp, &dir);
    let r = git::load(&dir).unwrap();
    assert_eq!(r.operation, None);
    assert_eq!(git::details(&dir, &r.head).unwrap().parents.len(), 2);
}

#[test]
fn git_rebase_mit_konflikt() {
    let tmp = Tmp::new();
    let dir = diverged(&tmp);
    let main = git::load(&dir).unwrap().head;
    git::act(&dir, &Action::Checkout { name: "neu".into() }).unwrap();
    let rebase = Action::Rebase { onto: "main".into() };
    assert!(git::act(&dir, &rebase).is_err());
    assert_eq!(git::load(&dir).unwrap().operation, Some("rebase"));
    resolve(&tmp, &dir);
    let r = git::load(&dir).unwrap();
    assert_eq!((r.operation, r.branch.as_str()), (None, "neu"));
    assert_eq!(git::details(&dir, &r.head).unwrap().parents, [main]);
}

#[test]
fn git_cherry_pick_und_auslassen() {
    let tmp = Tmp::new();
    let dir = diverged(&tmp);
    let other = git::load(&dir).unwrap().refs.into_iter().find(|r| r.name == "neu").unwrap().hash;
    let pick = Action::CherryPick { hash: other };
    assert!(git::act(&dir, &pick).is_err());
    assert_eq!(git::load(&dir).unwrap().operation, Some("cherry-pick"));
    git::act(&dir, &Action::Skip).unwrap();
    assert_eq!((git::load(&dir).unwrap().operation, tmp.read("a/f").as_str()), (None, "3\n"));

    assert!(git::act(&dir, &pick).is_err());
    resolve(&tmp, &dir);
    let r = git::load(&dir).unwrap();
    assert_eq!((r.operation, r.commits.iter().filter(|c| c.subject == "2").count()), (None, 2));
}

#[test]
fn git_cherry_pick_eines_merge_commits() {
    let tmp = Tmp::new();
    let dir = diverged(&tmp);
    let base = git::load(&dir).unwrap().head;
    assert!(git::act(&dir, &Action::Merge { name: "neu".into() }).is_err());
    resolve(&tmp, &dir);
    let merge = git::load(&dir).unwrap().head;
    git::act(&dir, &Action::Branch { name: "ziel".into(), at: base }).unwrap();
    git::act(&dir, &Action::CherryPick { hash: merge }).unwrap();
    assert_eq!(tmp.read("a/f"), "23\n");
}

#[test]
fn git_ohne_offenen_vorgang() {
    let tmp = Tmp::new();
    let dir = repo(&tmp);
    for action in [Action::Continue, Action::Skip, Action::Abort] {
        assert!(git::act(&dir, &action).unwrap_err().starts_with("err.git_noop"), "{action:?}");
    }
    for action in [Action::Merge { name: "--abort".into() }, Action::Rebase { onto: "-i".into() }, Action::CherryPick { hash: "--quit".into() }, Action::Revert { hash: "--quit".into() }, Action::Reset { hash: "--hard".into(), mode: ResetMode::Soft }] {
        assert!(git::act(&dir, &action).unwrap_err().starts_with("err.git_name"), "{action:?}");
    }
}

#[test]
fn git_revert_mit_konflikt() {
    let tmp = Tmp::new();
    let dir = diverged(&tmp);
    let head = git::load(&dir).unwrap().head;
    git::act(&dir, &Action::Revert { hash: head.clone() }).unwrap();
    assert_eq!(tmp.read("a/f"), "1\n");

    // Die Zeile wurde inzwischen wieder geändert, das erneute Zurücknehmen kollidiert.
    fs::write(tmp.p("a/f"), "4\n").unwrap();
    stage(&dir, &["f"]);
    commit(&dir, "4");
    let revert = Action::Revert { hash: head };
    assert!(git::act(&dir, &revert).is_err());
    assert_eq!(git::load(&dir).unwrap().operation, Some("revert"));
    git::act(&dir, &Action::Abort).unwrap();
    assert_eq!((git::load(&dir).unwrap().operation, tmp.read("a/f").as_str()), (None, "4\n"));

    assert!(git::act(&dir, &revert).is_err());
    resolve(&tmp, &dir);
    assert_eq!((git::load(&dir).unwrap().operation, tmp.read("a/f").as_str()), (None, "23\n"));
}

#[test]
fn git_revert_eines_merge_commits() {
    let tmp = Tmp::new();
    let dir = diverged(&tmp);
    assert!(git::act(&dir, &Action::Merge { name: "neu".into() }).is_err());
    resolve(&tmp, &dir);
    let merge = git::load(&dir).unwrap().head;
    git::act(&dir, &Action::Revert { hash: merge }).unwrap();
    assert_eq!(tmp.read("a/f"), "3\n");
}

#[test]
fn git_reset_in_allen_arten() {
    let tmp = Tmp::new();
    let dir = diverged(&tmp);
    let head = git::load(&dir).unwrap().head;
    let base = git::details(&dir, &head).unwrap().parents.remove(0);
    let reset = |hash: &str, mode| git::act(&dir, &Action::Reset { hash: hash.into(), mode }).unwrap();
    for (mode, code, text) in [(ResetMode::Soft, Some(('M', ' ')), "3\n"), (ResetMode::Mixed, Some((' ', 'M')), "3\n"), (ResetMode::Hard, None, "1\n")] {
        reset(&head, ResetMode::Hard);
        reset(&base, mode);
        assert_eq!(git::load(&dir).unwrap().head, base);
        assert_eq!(codes(&dir), code.map(|(i, w)| ("f".to_string(), i, w)).into_iter().collect::<Vec<_>>(), "{mode:?}");
        assert_eq!(tmp.read("a/f"), text, "{mode:?}");
    }
}


/// Staging der Zeilen mit genau diesen Texten (samt Vorzeichen) aus dem Diff.
fn lines(dir: &str, target: impl Fn() -> Target, wanted: &[&str]) {
    let shown = git::diff(dir, &target()).unwrap();
    let lines = shown.split('\n').enumerate().filter(|(_, l)| wanted.contains(l)).map(|(i, _)| i).collect();
    git::act(dir, &Action::Lines { target: target(), lines, shown }).unwrap();
}

fn indexed(dir: &str, path: &str) -> String {
    let out = Command::new("git").current_dir(dir).args(["show", &format!(":{path}")]).output().unwrap();
    assert!(out.status.success(), "{path} fehlt im Index");
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn git_einzelne_zeilen_vormerken_und_zuruecknehmen() {
    let tmp = Tmp::new();
    let dir = repo(&tmp);
    let base: String = (1..=20).map(|n| format!("{n}\n")).collect();
    fs::write(tmp.p("a/f"), &base).unwrap();
    stage(&dir, &["f"]);
    commit(&dir, "eins");
    // Zwei weit auseinanderliegende Stellen ergeben zwei Blöcke.
    let new = base.replace("2\n3\n", "zwei\ndrei\n").replace("18\n", "18\nneu\n");
    fs::write(tmp.p("a/f"), &new).unwrap();
    let work = || Target::Work { path: "f".into(), untracked: false };
    let index = || Target::Index { path: "f".into(), from: None };

    lines(&dir, work, &["+neu"]);
    assert_eq!(indexed(&dir, "f"), base.replace("18\n", "18\nneu\n"));
    lines(&dir, work, &["-2", "+zwei"]);
    assert_eq!(indexed(&dir, "f"), base.replace("2\n3\n", "3\nzwei\n").replace("18\n", "18\nneu\n"));
    lines(&dir, index, &["+neu"]);
    assert_eq!(indexed(&dir, "f"), base.replace("2\n3\n", "3\nzwei\n"));
    lines(&dir, index, &["-2"]);
    assert_eq!(indexed(&dir, "f"), base.replace("2\n3\n", "2\n3\nzwei\n"));
    assert_eq!(tmp.read("a/f"), new);

    let stale = Action::Lines { target: work(), lines: vec![0], shown: "alt".into() };
    assert!(git::act(&dir, &stale).unwrap_err().starts_with("err.git_changed"));
    let shown = git::diff(&dir, &work()).unwrap();
    let none = Action::Lines { target: work(), lines: vec![0], shown };
    assert!(git::act(&dir, &none).unwrap_err().starts_with("err.git_lines"));
}

#[test]
fn git_zeilen_neuer_und_geloeschter_dateien() {
    let tmp = Tmp::new();
    let dir = repo(&tmp);
    fs::write(tmp.p("a/mit leer"), "eins\r\nzwei\r\ndrei\r\n").unwrap();
    let new = || Target::Work { path: "mit leer".into(), untracked: true };
    let index = || Target::Index { path: "mit leer".into(), from: None };
    lines(&dir, new, &["+eins\r", "+drei\r"]);
    assert_eq!(indexed(&dir, "mit leer"), "eins\r\ndrei\r\n");
    lines(&dir, index, &["+eins\r"]);
    assert_eq!(indexed(&dir, "mit leer"), "drei\r\n");
    // Die letzte Zeile nimmt die neue Datei ganz aus dem Index.
    lines(&dir, index, &["+drei\r"]);
    assert_eq!(codes(&dir), [("mit leer".to_string(), '?', '?')]);

    stage(&dir, &["mit leer"]);
    commit(&dir, "eins");
    fs::remove_file(tmp.p("a/mit leer")).unwrap();
    let gone = || Target::Work { path: "mit leer".into(), untracked: false };
    lines(&dir, gone, &["-zwei\r"]);
    assert_eq!(indexed(&dir, "mit leer"), "eins\r\ndrei\r\n");
    lines(&dir, gone, &["-eins\r", "-drei\r"]);
    assert_eq!(codes(&dir), [("mit leer".to_string(), 'D', ' ')]);
    lines(&dir, index, &["-zwei\r"]);
    assert_eq!(indexed(&dir, "mit leer"), "zwei\r\n");
}

#[test]
fn git_zeilen_ohne_zeilenende_und_nach_umbenennung() {
    let tmp = Tmp::new();
    let dir = repo(&tmp);
    fs::write(tmp.p("a/f"), "a\nb").unwrap();
    stage(&dir, &["f"]);
    commit(&dir, "eins");
    fs::write(tmp.p("a/f"), "a\nb\nc\n").unwrap();
    let work = || Target::Work { path: "f".into(), untracked: false };
    let index = || Target::Index { path: "f".into(), from: None };
    lines(&dir, work, &["+c"]);
    assert_eq!(indexed(&dir, "f"), "a\nb\nc\n");
    stage(&dir, &["f"]);
    lines(&dir, index, &["-b"]);
    assert_eq!(indexed(&dir, "f"), "a\nb\nb\nc\n");

    let text: String = (1..=10).map(|n| format!("{n}\n")).collect();
    fs::write(tmp.p("a/alt"), &text).unwrap();
    stage(&dir, &["alt"]);
    commit(&dir, "zwei");
    fs::rename(tmp.p("a/alt"), tmp.p("a/neu")).unwrap();
    fs::write(tmp.p("a/neu"), format!("{text}x\ny\n")).unwrap();
    stage(&dir, &["alt", "neu"]);
    lines(&dir, || Target::Index { path: "neu".into(), from: Some("alt".into()) }, &["+x"]);
    // Die Umbenennung selbst bleibt vorgemerkt.
    assert_eq!(indexed(&dir, "neu"), format!("{text}y\n"));
}

/// Verwirft die Zeilen mit genau diesen Texten (samt Vorzeichen) im Arbeitsverzeichnis.
fn discard(dir: &str, path: &str, untracked: bool, wanted: &[&str]) {
    let target = || Target::Work { path: path.into(), untracked };
    let shown = git::diff(dir, &target()).unwrap();
    let lines = shown.split('\n').enumerate().filter(|(_, l)| wanted.contains(l)).map(|(i, _)| i).collect();
    git::act(dir, &Action::DiscardLines { target: target(), lines, shown }).unwrap();
}

#[test]
fn git_einzelne_zeilen_verwerfen() {
    let tmp = Tmp::new();
    let dir = repo(&tmp);
    let base: String = (1..=20).map(|n| format!("{n}\n")).collect();
    fs::write(tmp.p("a/f"), &base).unwrap();
    stage(&dir, &["f"]);
    commit(&dir, "eins");
    // Eine vorgemerkte Änderung muss im Index und in der Datei stehen bleiben.
    let staged = base.replace("10\n", "zehn\n");
    fs::write(tmp.p("a/f"), &staged).unwrap();
    stage(&dir, &["f"]);
    fs::write(tmp.p("a/f"), staged.replace("2\n3\n", "zwei\ndrei\n").replace("18\n", "18\nneu\n")).unwrap();

    discard(&dir, "f", false, &["+neu"]);
    assert_eq!(tmp.read("a/f"), staged.replace("2\n3\n", "zwei\ndrei\n"));
    discard(&dir, "f", false, &["-2", "+zwei"]);
    assert_eq!(tmp.read("a/f"), staged.replace("2\n3\n", "2\ndrei\n"));
    assert_eq!(indexed(&dir, "f"), staged);

    let work = || Target::Work { path: "f".into(), untracked: false };
    let stale = Action::DiscardLines { target: work(), lines: vec![0], shown: "alt".into() };
    assert!(git::act(&dir, &stale).unwrap_err().starts_with("err.git_changed"));
    let index = || Target::Index { path: "f".into(), from: None };
    let shown = git::diff(&dir, &index()).unwrap();
    let wrong = Action::DiscardLines { target: index(), lines: vec![0], shown };
    assert!(git::act(&dir, &wrong).unwrap_err().starts_with("err.git_lines"));
}

#[test]
fn git_zeilen_in_neuen_und_geloeschten_dateien_verwerfen() {
    let tmp = Tmp::new();
    let dir = repo(&tmp);
    fs::write(tmp.p("a/mit leer"), "eins\r\nzwei\r\ndrei").unwrap();
    discard(&dir, "mit leer", true, &["+zwei\r"]);
    assert_eq!(tmp.read("a/mit leer"), "eins\r\ndrei");
    // Ohne jede Zeile verschwindet die neue Datei.
    discard(&dir, "mit leer", true, &["+eins\r", "+drei"]);
    assert!(!tmp.p("a/mit leer").exists());

    fs::write(tmp.p("a/f"), "a\nb\nc\n").unwrap();
    stage(&dir, &["f"]);
    commit(&dir, "eins");
    fs::remove_file(tmp.p("a/f")).unwrap();
    discard(&dir, "f", false, &["-b"]);
    assert_eq!(tmp.read("a/f"), "b\n");

    // Mit autocrlf behält die Datei ihre Windows-Zeilenenden.
    let out = Command::new("git").current_dir(&dir).args(["config", "core.autocrlf", "true"]).output().unwrap();
    assert!(out.status.success());
    fs::write(tmp.p("a/f"), "a\r\nb\r\nneu\r\nc\r\nx\r\n").unwrap();
    discard(&dir, "f", false, &["+neu"]);
    assert_eq!(tmp.read("a/f"), "a\r\nb\r\nc\r\nx\r\n");
}

#[test]
fn git_dateiverlauf_und_blame() {
    let tmp = Tmp::new();
    let dir = repo(&tmp);
    // Der Name sähe als Muster auch andere Dateien.
    fs::write(tmp.p("a/[a] alt"), "eins\r\nzwei\r\ndrei\r\n").unwrap();
    fs::write(tmp.p("a/a alt"), "fremd\n").unwrap();
    stage(&dir, &["[a] alt", "a alt"]);
    commit(&dir, "anlegen");
    let first = git::load(&dir).unwrap().head;
    fs::rename(tmp.p("a/[a] alt"), tmp.p("a/neu")).unwrap();
    stage(&dir, &["[a] alt", "neu"]);
    commit(&dir, "umbenennen");
    fs::write(tmp.p("a/neu"), "eins\r\nZWEI\r\ndrei\r\n").unwrap();
    stage(&dir, &["neu"]);
    commit(&dir, "aendern");
    let head = git::load(&dir).unwrap().head;

    let list = git::history(&dir, &head, "neu").unwrap();
    let seen: Vec<_> = list.iter().map(|r| (r.commit.subject.as_str(), r.code, r.path.as_str(), r.from.as_deref())).collect();
    assert_eq!(seen, [("aendern", 'M', "neu", None), ("umbenennen", 'R', "neu", Some("[a] alt")), ("anlegen", 'A', "[a] alt", None)]);

    let blame = git::blame(&dir, &head, "neu").unwrap();
    let lines: Vec<_> = blame.lines.iter().map(|l| (l.text.as_str(), l.subject.as_str(), l.hash == first)).collect();
    assert_eq!(lines, [("eins", "anlegen", true), ("ZWEI", "aendern", false), ("drei", "anlegen", true)]);
    assert!(blame.lines.iter().all(|l| !l.author.is_empty() && l.time > 0) && !blame.truncated);
    assert_eq!(git::blame(&dir, &first, "[a] alt").unwrap().lines.len(), 3);

    assert!(git::history(&dir, "--all", "neu").unwrap_err().starts_with("err.git_name"));
    assert!(git::blame(&dir, &head, "fehlt").unwrap_err().starts_with("err.git"));
    fs::write(tmp.p("a/bin"), [0u8, 1, 2]).unwrap();
    stage(&dir, &["bin"]);
    commit(&dir, "binaer");
    let head = git::load(&dir).unwrap().head;
    assert!(git::blame(&dir, &head, "bin").unwrap_err().starts_with("err.git_binary"));
}

#[test]
fn git_blame_nicht_committet() {
    let tmp = Tmp::new();
    let dir = repo(&tmp);
    fs::write(tmp.p("a/alt"), "eins\nzwei\ndrei\n").unwrap();
    stage(&dir, &["alt"]);
    commit(&dir, "anlegen");
    let head = git::load(&dir).unwrap().head;
    let zero = |hash: &str| hash.bytes().all(|b| b == b'0');
    let seen = |path: &str| -> Vec<(String, bool)> { git::blame(&dir, "work", path).unwrap().lines.into_iter().map(|l| (l.text, zero(&l.hash))).collect() };
    let lines = |list: &[(&str, bool)]| -> Vec<(String, bool)> { list.iter().map(|(t, z)| (t.to_string(), *z)).collect() };

    // Vorgemerkte und nicht vorgemerkte Änderungen zählen beide, auch nach einer Umbenennung.
    fs::rename(tmp.p("a/alt"), tmp.p("a/neu")).unwrap();
    fs::write(tmp.p("a/neu"), "eins\nZWEI\ndrei\n").unwrap();
    stage(&dir, &["alt", "neu"]);
    fs::write(tmp.p("a/neu"), "eins\nZWEI\ndrei\nvier\n").unwrap();
    assert_eq!(seen("neu"), lines(&[("eins", false), ("ZWEI", true), ("drei", false), ("vier", true)]));
    let diff = git::diff(&dir, &git::Target::Head { path: "neu".into(), from: Some("alt".into()) }).unwrap();
    assert!(diff.contains("rename from alt") && diff.contains("\n+ZWEI\n") && diff.contains("\n+vier\n"), "{diff}");

    // Neue Dateien lassen sich erst blamen, wenn sie vorgemerkt sind.
    fs::write(tmp.p("a/frisch"), "x\n").unwrap();
    assert!(git::blame(&dir, "work", "frisch").unwrap_err().starts_with("err.git"));
    stage(&dir, &["frisch"]);
    assert_eq!(seen("frisch"), lines(&[("x", true)]));
    assert!(git::history(&dir, &head, "frisch").unwrap().is_empty());
}

/// Nimmt eine Anfrage an, antwortet mit `reply` und liefert, was ankam.
fn http_once(reply: &'static [u8]) -> (String, std::thread::JoinHandle<String>) {
    use std::io::{Read, Write};
    let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", server.local_addr().unwrap());
    let thread = std::thread::spawn(move || {
        let (mut stream, _) = server.accept().unwrap();
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let (mut head, mut length) = (String::new(), 0);
        loop {
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                length = v.trim().parse().unwrap();
            }
            if line == "\r\n" || line.is_empty() {
                break;
            }
            head.push_str(&line);
        }
        let mut body = vec![0; length];
        reader.read_exact(&mut body).unwrap();
        stream.write_all(reply).unwrap();
        head + &String::from_utf8(body).unwrap()
    });
    (url, thread)
}

#[test]
fn api_anfrage_und_fehlerstatus() {
    for method in ["POST", "GET", "DELETE"] {
        let (url, server) = http_once(b"HTTP/1.1 404 Not Found\r\nX-Test: ja\r\nContent-Length: 6\r\nConnection: close\r\n\r\nfehlt!");
        let req = api::Request { method: method.into(), url: format!("{url}/a?b=1"), headers: vec![("X-Key".into(), "geheim".into())], body: "{\"n\":1}".into(), ..Default::default() };
        let res = api::send(&req).unwrap();
        assert_eq!((res.status, res.body.as_str(), res.size, res.binary), (404, "fehlt!", 6, false), "{method}");
        assert!(res.headers.contains(&("x-test".into(), "ja".into())));
        let got = server.join().unwrap();
        assert!(got.starts_with(&format!("{method} /a?b=1 HTTP/1.1")), "{got}");
        assert!(got.to_ascii_lowercase().contains("x-key: geheim"), "{got}");
        assert!(got.ends_with("{\"n\":1}"), "{got}");
    }
}

#[test]
fn api_rohdaten_ersetzen_den_body() {
    let (url, server) = http_once(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
    let req = api::Request { method: "POST".into(), url, body: "alt".into(), raw: Some(b"a\0b".to_vec()), ..Default::default() };
    api::send(&req).unwrap();
    let got = server.join().unwrap();
    assert!(got.ends_with("a\0b"), "{got:?}");
    assert!(got.to_ascii_lowercase().contains("content-length: 3"), "{got:?}");
}

#[test]
fn datei_upload_aus_beschreibung() {
    let neu = api::parse_spec(
        r##"{"openapi":"3.1.0","components":{"schemas":{"U":{"type":"object","required":["datei"],"properties":{
                "datei":{"type":"string","format":"binary"},
                "mehr":{"type":"array","items":{"type":"string","contentMediaType":"image/png","format":"binary"}},
                "titel":{"type":"string","example":"Bild"}}}}},
            "paths":{"/u":{"post":{"requestBody":{"content":{"multipart/form-data":{"schema":{"$ref":"#/components/schemas/U"}}}}}}}}"##,
        "",
    )
    .unwrap();
    let alt = api::parse_spec(
        r#"{"swagger":"2.0","paths":{"/u":{"post":{"consumes":["multipart/form-data"],"parameters":[
            {"in":"formData","name":"datei","type":"file","required":true},
            {"in":"formData","name":"titel","type":"string","default":"Bild"}]}}}}"#,
        "",
    )
    .unwrap();
    let part = |on, key: &str, value: &str, file| api::Part { on, key: key.into(), value: value.into(), file };
    for op in [&neu.operations[0], &alt.operations[0]] {
        assert!(op.multipart && op.body.is_empty() && op.headers.is_empty());
        assert!(op.form.contains(&part(true, "datei", "", true)), "{:?}", op.form);
        assert!(op.form.contains(&part(false, "titel", "Bild", false)), "{:?}", op.form);
    }
    assert!(neu.operations[0].form.contains(&part(false, "mehr", "", true)));
}

#[test]
fn api_nur_http() {
    let req = api::Request { method: "GET".into(), url: "file:///etc/passwd".into(), ..Default::default() };
    assert!(api::send(&req).unwrap_err().starts_with("err.api_url"));
}

#[test]
fn openapi_3_aus_yaml() {
    let spec = api::parse_spec(
        "
openapi: 3.0.3
info: { title: Laden }
servers: [{ url: /v1 }]
components:
  securitySchemes:
    key: { type: apiKey, in: header, name: X-Api-Key }
  parameters:
    Id: { name: id, in: path, required: true, schema: { type: integer } }
  schemas:
    Knoten:
      type: object
      properties:
        name: { type: string, example: Ast }
        id: { type: integer, readOnly: true }
        kinder: { type: array, items: { $ref: '#/components/schemas/Knoten' } }
security: [{ key: [] }]
paths:
  /knoten/{id}:
    parameters: [{ $ref: '#/components/parameters/Id' }]
    put:
      summary: Knoten ändern
      tags: [Baum]
      parameters:
        - { name: trocken, in: query, schema: { type: boolean, default: false } }
      requestBody:
        content:
          application/json:
            schema: { $ref: '#/components/schemas/Knoten' }
      responses: { 200: { description: ok } }
",
        "https://laden.test:8443/docs/openapi.yaml",
    )
    .unwrap();
    assert_eq!(spec.title, "Laden");
    let op = &spec.operations[0];
    assert_eq!((op.method.as_str(), op.name.as_str(), op.group.as_str()), ("PUT", "Knoten ändern", "Baum"));
    assert_eq!(op.url, "{{baseUrl}}/knoten/{id}");
    assert_eq!(spec.variables, [("baseUrl".to_owned(), "https://laden.test:8443/v1".to_owned()), ("key".to_owned(), String::new())]);
    assert_eq!(op.params, [api::Field { on: false, key: "trocken".into(), value: "false".into() }]);
    assert_eq!(op.headers[0], api::Field { on: true, key: "X-Api-Key".into(), value: "{{key}}".into() });
    assert_eq!(op.headers[1], api::Field { on: true, key: "Content-Type".into(), value: "application/json".into() });
    let body: serde_json::Value = serde_json::from_str(&op.body).unwrap();
    assert_eq!(body["name"], "Ast");
    assert!(body.get("id").is_none());
    assert_eq!(body["kinder"][0]["name"], "Ast");
}

#[test]
fn swagger_2_aus_url() {
    const DOC: &str = r##"{"swagger":"2.0","info":{"title":"Alt"},"basePath":"/api",
        "definitions":{"P":{"type":"object","properties":{"alter":{"type":"integer"}}}},
        "paths":{"/p":{"post":{"operationId":"neu","parameters":[{"in":"body","name":"b","schema":{"$ref":"#/definitions/P"}}]}},
                 "/f":{"post":{"parameters":[{"in":"formData","name":"q","type":"string","default":"a b&c"}]}}}}"##;
    let reply = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{DOC}", DOC.len());
    let (url, server) = http_once(reply.leak().as_bytes());
    let spec = api::import(&format!("{url}/swagger.json")).unwrap();
    server.join().unwrap();
    let by = |name: &str| spec.operations.iter().find(|o| o.name == name).unwrap();
    assert_eq!(by("neu").url, "{{baseUrl}}/p");
    assert_eq!(spec.variables, [("baseUrl".to_owned(), format!("{url}/api"))]);
    assert_eq!(serde_json::from_str::<serde_json::Value>(&by("neu").body).unwrap(), serde_json::json!({ "alter": 0 }));
    assert_eq!(by("/f").body, "q=a%20b%26c");
}

#[test]
fn anmeldung_als_variable() {
    let spec = api::parse_spec(
        r#"{"openapi":"3.0.0","components":{"securitySchemes":{"b":{"type":"http","scheme":"bearer"}}},
            "security":[{"b":[]}],"paths":{"/a":{"get":{}},"/c":{"get":{}},"/offen":{"get":{"security":[]}}}}"#,
        "",
    )
    .unwrap();
    let bearer = api::Field { on: true, key: "Authorization".into(), value: "Bearer {{token}}".into() };
    assert_eq!(spec.operations[0].headers, [bearer]);
    assert!(spec.operations[2].headers.is_empty());
    let names: Vec<_> = spec.variables.iter().map(|v| v.0.as_str()).collect();
    assert_eq!(names, ["baseUrl", "token"]);
}

#[test]
fn swagger_ungueltig() {
    assert!(api::import("<html>Swagger UI</html>").unwrap_err().starts_with("err.api_spec"));
    assert!(api::import(r#"{"openapi":"3.0.0","paths":{}}"#).unwrap_err().starts_with("err.api_spec_empty"));
}

#[test]
fn api_ohne_body() {
    for method in ["POST", "PUT", "PATCH", "DELETE", "GET", "HEAD"] {
        let (url, server) = http_once(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        let res = api::send(&api::Request { method: method.into(), url, ..Default::default() }).unwrap();
        assert_eq!((res.status, res.size), (200, 0), "{method}");
        let got = server.join().unwrap().to_ascii_lowercase();
        // Ohne Längenangabe dürfte der Server nicht auf einen Body warten müssen.
        assert!(!got.contains("transfer-encoding"), "{got}");
    }
}

#[test]
fn tokens_verschluesselt_speichern() {
    let key = || Some([7u8; 32]);
    let plain = serde_json::json!({"view":"api","api":{"envs":[{"id":"e","vars":[{"key":"token","value":"geheim ä"},{"key":"leer","value":""}]}]}});
    let mut stored = plain.clone();
    assert!(secrets::seal(&mut stored, &serde_json::Value::Null, key));
    let text = stored.to_string();
    assert!(!text.contains("geheim") && text.contains("enc:v1:"), "{text}");

    let mut loaded = stored.clone();
    secrets::open(&mut loaded, key);
    assert_eq!(loaded, plain);

    // Falscher oder fehlender Schlüssel: nichts anzeigen, beim Speichern aber nichts verlieren
    for wrong in [Some([8u8; 32]), None] {
        let mut locked = stored.clone();
        secrets::open(&mut locked, || wrong);
        assert_eq!(locked["api"]["envs"][0]["vars"][0]["value"], "");
        assert!(secrets::seal(&mut locked, &stored, || None));
        assert_eq!(locked, stored);
    }

    // Ohne Schlüssel kommt kein neuer Klartext in die Datei, der bisherige Inhalt bleibt
    let mut changed = plain.clone();
    changed["api"]["envs"][0]["vars"][0]["value"] = "neu".into();
    let mut kept = changed.clone();
    assert!(!secrets::seal(&mut kept, &stored, || None));
    assert_eq!(kept, stored);
    assert!(!secrets::seal(&mut changed, &serde_json::Value::Null, || None));
    assert_eq!(changed["api"]["envs"][0]["vars"][0]["value"], "");
}

#[test]
fn anmelde_header_stehen_verschluesselt_in_der_datei() {
    let key = || Some([7u8; 32]);
    let plain = serde_json::json!({"api":{"items":[{"id":"i","headers":[
        {"on":true,"key":"Authorization","value":"Bearer geheim"},
        {"on":false,"key":" authorization ","value":"Basic {{basic}}xyz"},
        {"on":true,"key":"Proxy-Authorization","value":"Basic cHJveHk="},
        {"on":true,"key":"Authorization","value":"Bearer {{token}}"},
        {"on":true,"key":"Accept","value":"text/plain"},
        {"on":true,"key":"x-api-key","value":"geheim-api"},
        {"on":true,"key":"Cookie","value":"sid=geheim; theme={{theme}}"},
        {"on":true,"key":"X-API-Key","value":"{{apiKey}}"},
        {"on":true,"key":"X-Auth-Token","value":"geheim-token"},
        {"on":true,"key":"api_key","value":"geheim-key"},
        {"on":true,"key":"Client-SECRET","value":"geheim-secret"}]}]}});
    let mut stored = plain.clone();
    assert!(secrets::seal(&mut stored, &serde_json::Value::Null, key));
    let text = stored.to_string();
    assert!(!["geheim", "xyz", "cHJveHk"].iter().any(|s| text.contains(s)), "{text}");
    // Verweise auf Variablen und andere Header bleiben lesbar
    assert!(["Bearer {{token}}", "text/plain", "{{apiKey}}"].iter().all(|s| text.contains(s)), "{text}");

    let mut loaded = stored.clone();
    secrets::open(&mut loaded, key);
    assert_eq!(loaded, plain);

    let mut locked = stored.clone();
    secrets::open(&mut locked, || None);
    assert_eq!(locked["api"]["items"][0]["headers"][0]["value"], "");
    assert!(secrets::seal(&mut locked, &stored, || None));
    assert_eq!(locked, stored);

    // Ohne Schlüssel: kein neuer Klartext, Verweise werden trotzdem gespeichert
    let mut new = plain.clone();
    assert!(!secrets::seal(&mut new, &serde_json::Value::Null, || None));
    assert!(!new.to_string().contains("geheim"));
    assert_eq!(new["api"]["items"][0]["headers"][3]["value"], "Bearer {{token}}");
}

#[test]
fn geheime_parameter_stehen_verschluesselt_in_der_datei() {
    let key = || Some([7u8; 32]);
    let plain = serde_json::json!({"api":{"items":[{"id":"i",
        "headers":[{"on":true,"key":"X-Api-Key","value":"geheim-header"}],
        "params":[
            {"on":true,"key":"api_key","value":"geheim-key"},
            {"on":false,"key":"Access_Token","value":"geheim-token"},
            {"on":true,"key":"client_secret","value":"{{secret}}"},
            {"on":true,"key":"page","value":"seite-2"}]}]}});
    let mut stored = plain.clone();
    assert!(secrets::seal(&mut stored, &serde_json::Value::Null, key));
    let text = stored.to_string();
    assert!(!text.contains("geheim"), "{text}");
    assert!(["{{secret}}", "seite-2"].iter().all(|s| text.contains(s)), "{text}");

    let mut loaded = stored.clone();
    secrets::open(&mut loaded, key);
    assert_eq!(loaded, plain);

    let mut locked = stored.clone();
    secrets::open(&mut locked, || None);
    assert_eq!(locked["api"]["items"][0]["params"][0]["value"], "");
    assert!(secrets::seal(&mut locked, &stored, || None));
    assert_eq!(locked, stored);
}

#[test]
fn geheime_formularfelder_stehen_verschluesselt_in_der_datei() {
    let key = || Some([7u8; 32]);
    let plain = serde_json::json!({"api":{"items":[{"id":"i","form":[
        {"on":true,"key":"client_secret","value":"geheim-feld","file":false},
        {"on":false,"key":"Token","value":"geheim-token","file":false},
        {"on":true,"key":"api_key","value":"{{apiKey}}","file":false},
        {"on":true,"key":"User_Password","value":"geheim-passwort","file":false},
        {"on":true,"key":"keyfile","value":"schluessel.pem","file":true},
        {"on":true,"key":"titel","value":"Bild","file":false}]}]}});
    let mut stored = plain.clone();
    assert!(secrets::seal(&mut stored, &serde_json::Value::Null, key));
    let text = stored.to_string();
    assert!(!text.contains("geheim"), "{text}");
    assert!(["{{apiKey}}", "schluessel.pem", "Bild"].iter().all(|s| text.contains(s)), "{text}");

    let mut loaded = stored.clone();
    secrets::open(&mut loaded, key);
    assert_eq!(loaded, plain);

    let mut locked = stored.clone();
    secrets::open(&mut locked, || None);
    assert_eq!(locked["api"]["items"][0]["form"][0]["value"], "");
    assert!(secrets::seal(&mut locked, &stored, || None));
    assert_eq!(locked, stored);
}

#[test]
fn git_ignorieren() {
    let tmp = Tmp::new();
    let dir = repo(&tmp);
    fs::write(tmp.p("a/da"), "1\n").unwrap();
    stage(&dir, &["da"]);
    commit(&dir, "eins");
    // Vorhandener Eintrag ohne Zeilenende darf nicht mit dem neuen verschmelzen.
    fs::write(tmp.p("a/.gitignore"), "alt").unwrap();
    fs::create_dir(tmp.p("a/sub")).unwrap();
    let names = ["#x", "!y", "a[1].txt", "ende ", "sub/neu"];
    for name in names.iter().chain(&["a1.txt", "neu"]) {
        fs::write(tmp.p(&format!("a/{name}")), "x").unwrap();
    }
    let ignore = |paths: &[&str]| git::act(&dir, &Action::Ignore { paths: paths.iter().map(|p| p.to_string()).collect() });
    ignore(&names).unwrap();
    // Nur genau die gewählten Dateien verschwinden; „sub/neu“ trifft nicht auch „neu“.
    let left: Vec<_> = codes(&dir).into_iter().map(|c| c.0).collect();
    assert_eq!(left, [".gitignore", "a1.txt", "neu"]);
    assert!(tmp.read("a/.gitignore").starts_with("alt\n/#x\n"));

    // Versionierte, fremde und erfundene Pfade ändern nichts.
    let before = tmp.read("a/.gitignore");
    for path in ["da", "../b", "gibt-es-nicht", "neu\n*"] {
        assert!(ignore(&[path]).unwrap_err().starts_with("err.git_name"), "{path:?}");
    }
    assert_eq!(tmp.read("a/.gitignore"), before);

    // Ein Ordner wird ein einziger Eintrag, auch mit Sonderzeichen im Namen.
    fs::create_dir_all(tmp.p("a/bau [1]/tief")).unwrap();
    fs::write(tmp.p("a/bau [1]/tief/x"), "x").unwrap();
    ignore(&["bau [1]/"]).unwrap();
    assert!(tmp.read("a/.gitignore").ends_with("\n/bau \\[1]/\n"));
    assert_eq!(codes(&dir).len(), 3);
    for path in ["gibt-es-nicht/", "../", "/"] {
        assert!(ignore(&[path]).unwrap_err().starts_with("err.git_name"), "{path:?}");
    }
}

fn pack(sources: &[String], dest: &str) -> Result<Archived, String> {
    archive::zip(sources, dest, &|_| {}, &AtomicBool::new(false))
}
fn unpack(sources: &[String], dest: &str) -> Archived {
    archive::unzip(sources, dest, &|_| {}, &AtomicBool::new(false)).unwrap()
}
/// Zip mit beliebigen Eintragsnamen, wie es fremde Programme liefern könnten.
fn raw_zip(path: PathBuf, names: &[&str]) {
    let mut w = zip::ZipWriter::new(fs::File::create(path).unwrap());
    for name in names {
        w.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
        std::io::Write::write_all(&mut w, b"x").unwrap();
    }
    w.finish().unwrap();
}
fn count(dir: PathBuf) -> usize {
    fs::read_dir(dir).unwrap().count()
}

#[test]
fn zip_packt_ordner_und_entpackt_ihn_wieder() {
    let d = Tmp::new();
    fs::create_dir_all(d.p("a/o/u/leer")).unwrap();
    fs::write(d.p("a/o/ü.txt"), "neu".repeat(1000)).unwrap();
    fs::write(d.p("a/o/u/.punkt"), "p").unwrap();
    let old = filetime::FileTime::from_unix_time(1_600_000_000, 0);
    filetime::set_file_mtime(d.p("a/o/ü.txt"), old).unwrap();
    let packed = pack(&[d.s("a/o")], &d.s("b")).unwrap();
    assert_eq!(packed.names, ["o.zip"]);
    // Vorhandenes wird nicht überschrieben.
    assert_eq!(pack(&[d.s("a/o")], &d.s("b")).unwrap().names, ["o (2).zip"]);
    let out = unpack(&[d.s("b/o.zip")], &d.s("b"));
    assert!(out.errors.is_empty());
    assert_eq!(out.names, ["o"]);
    assert_eq!(d.read("b/o/ü.txt"), "neu".repeat(1000));
    assert_eq!(d.read("b/o/u/.punkt"), "p");
    assert!(d.p("b/o/u/leer").is_dir());
    let time = filetime::FileTime::from_last_modification_time(&fs::metadata(d.p("b/o/ü.txt")).unwrap());
    assert_eq!(time.unix_seconds(), 1_600_000_000);
    assert_eq!(unpack(&[d.s("b/o.zip")], &d.s("b")).names, ["o (2)"]);
    // Keine Zwischendateien
    assert_eq!(count(d.p("b")), 4);
}

#[test]
fn zip_mit_mehreren_eintraegen() {
    let d = Tmp::new();
    fs::write(d.p("a/x.txt"), "x").unwrap();
    fs::write(d.p("a/y.txt"), "y").unwrap();
    assert_eq!(pack(&[d.s("a/x.txt"), d.s("a/y.txt")], &d.s("b")).unwrap().names, ["a.zip"]);
    // Ohne gemeinsamen Ordner im Archiv entsteht einer mit dessen Namen.
    assert_eq!(unpack(&[d.s("b/a.zip")], &d.s("b")).names, ["a"]);
    assert_eq!(d.read("b/a/y.txt"), "y");
}

#[test]
fn zip_nicht_in_sich_selbst_und_abbruch_hinterlaesst_nichts() {
    let d = Tmp::new();
    fs::create_dir_all(d.p("a/o/u")).unwrap();
    fs::write(d.p("a/o/x"), "x").unwrap();
    assert!(pack(&[d.s("a/o")], &d.s("a/o/u")).is_err());
    assert_eq!(count(d.p("a/o/u")), 0);
    let stop = AtomicBool::new(true);
    assert!(archive::zip(&[d.s("a/o")], &d.s("b"), &|_| {}, &stop).unwrap().aborted);
    raw_zip(d.p("a/z.zip"), &["f"]);
    assert!(archive::unzip(&[d.s("a/z.zip")], &d.s("b"), &|_| {}, &stop).unwrap().aborted);
    assert_eq!(count(d.p("b")), 0);
}

#[test]
fn entpacken_lehnt_boese_und_kaputte_archive_ab() {
    let d = Tmp::new();
    raw_zip(d.p("a/boese.zip"), &["gut", "../../raus"]);
    fs::write(d.p("a/kaputt.zip"), "kein Zip").unwrap();
    // Doppelter Pfad: Datei und Ordner gleichen Namens brechen erst beim Schreiben ab.
    raw_zip(d.p("a/doppelt.zip"), &["f", "f/g"]);
    raw_zip(d.p("a/gut.zip"), &["o/f", "__MACOSX/o/._f"]);
    let out = unpack(&[d.s("a/boese.zip"), d.s("a/kaputt.zip"), d.s("a/doppelt.zip"), d.s("a/gut.zip")], &d.s("b"));
    assert_eq!(out.errors.len(), 3);
    assert_eq!(out.names, ["o"]);
    assert_eq!(count(d.p("b")), 1);
    assert!(!d.p("raus").exists());
}

#[cfg(unix)]
#[test]
fn zip_laesst_verknuepfungen_aus_und_behaelt_rechte() {
    use std::os::unix::fs::{symlink, PermissionsExt};
    let d = Tmp::new();
    fs::create_dir(d.p("a/o")).unwrap();
    fs::write(d.p("a/o/run"), "#!").unwrap();
    fs::set_permissions(d.p("a/o/run"), fs::Permissions::from_mode(0o755)).unwrap();
    symlink(d.p("a"), d.p("a/o/link")).unwrap();
    assert_eq!(pack(&[d.s("a/o")], &d.s("b")).unwrap().skipped, 1);
    unpack(&[d.s("b/o.zip")], &d.s("b"));
    assert_eq!(fs::metadata(d.p("b/o/run")).unwrap().permissions().mode() & 0o777, 0o755);
    assert!(fs::symlink_metadata(d.p("b/o/link")).is_err());
}

/// Liefert die Seiten nach Pfad aus. Ein Inhalt „-> ziel“ ist eine Weiterleitung, Unbekanntes ergibt 404.
fn http_site(pages: &'static [(&'static str, &'static str)]) -> String {
    use std::io::Write;
    let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", server.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in server.incoming() {
            let mut stream = stream.unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut first = String::new();
            reader.read_line(&mut first).unwrap();
            let mut line = String::new();
            while reader.read_line(&mut line).unwrap() > 2 {
                line.clear();
            }
            let path = first.split([' ', '?']).nth(1).unwrap_or_default();
            let body = pages.iter().find(|p| p.0 == path).map(|p| p.1);
            let reply = match body {
                Some(b) if b.starts_with("-> ") => format!("HTTP/1.1 302 Found\r\nLocation: {}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n", &b[3..]),
                Some(b) => format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{b}", b.len()),
                None => "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into(),
            };
            stream.write_all(reply.as_bytes()).unwrap();
        }
    });
    url
}

fn imported(url: &str) -> (String, String) {
    let spec = api::import(url).unwrap();
    (spec.title, spec.variables[0].1.clone())
}

#[test]
fn swagger_ui_mit_initializer() {
    let url = http_site(&[
        ("/ui", "-> /ui/index.html"),
        ("/ui/index.html", r#"<html><script src="./swagger-ui-bundle.js"></script><script src="./swagger-initializer.js" charset="UTF-8"></script></html>"#),
        ("/ui/swagger-ui-bundle.js", r#"url: "falsch.json""#),
        ("/ui/swagger-initializer.js", "window.ui = SwaggerUIBundle({\n  // url: 'alt.json',\n  validatorUrl: 'v',\n  url: \"spec.json\",\n});"),
        ("/ui/spec.json", r#"{"openapi":"3.0.0","info":{"title":"A"},"paths":{"/a":{"get":{}}}}"#),
    ]);
    assert_eq!(imported(&format!("{url}/ui")), ("A".into(), url));
}

#[test]
fn swagger_ui_mit_eingebetteter_adresse() {
    // FastAPI
    let url = http_site(&[
        ("/docs", "<!DOCTYPE html><script>const ui = SwaggerUIBundle({ url: '/openapi.json', oauth2RedirectUrl: 'x' })</script>"),
        ("/openapi.json", r#"{"openapi":"3.1.0","info":{"title":"F"},"paths":{"/a":{"get":{}}}}"#),
    ]);
    assert_eq!(imported(&format!("{url}/docs")), ("F".into(), url));
}

#[test]
fn swagger_ui_mit_mehreren_beschreibungen() {
    // Swashbuckle: relative Adressen in index.js
    let url = http_site(&[
        ("/swagger/index.html", r#"<html><script src="index.js"></script></html>"#),
        ("/swagger/index.js", r#"var c = JSON.parse('{"urls":[{"url":"v1/swagger.json","name":"API V1"},{"url":"v2/swagger.json","name":"API V2"}]}');"#),
        ("/swagger/v1/swagger.json", r#"{"openapi":"3.0.1","info":{"title":"V1"},"paths":{"/a":{"get":{}}}}"#),
        ("/swagger/v2/swagger.json", r#"{"openapi":"3.0.1","info":{"title":"V2"},"paths":{"/a":{"get":{}}}}"#),
    ]);
    assert_eq!(imported(&format!("{url}/swagger/index.html")).0, "V1");
    assert_eq!(imported(&format!("{url}/swagger/index.html?urls.primaryName=API%20V2")).0, "V2");
}

#[test]
fn swagger_ui_mit_konfiguration() {
    // springdoc: die Vorgabe Petstore darf nicht gewinnen
    let url = http_site(&[
        ("/swagger-ui/index.html", r#"<html><script src="./swagger-initializer.js"></script></html>"#),
        ("/swagger-ui/swagger-initializer.js", r#"SwaggerUIBundle({ url: "https://petstore.invalid/swagger.json", "configUrl" : "/v3/api-docs/swagger-config" });"#),
        ("/v3/api-docs/swagger-config", r#"{"configUrl":"/v3/api-docs/swagger-config","url":"/v3/api-docs"}"#),
        ("/v3/api-docs", r#"{"openapi":"3.0.1","info":{"title":"S"},"paths":{"/a":{"get":{}}}}"#),
    ]);
    assert_eq!(imported(&format!("{url}/swagger-ui/index.html")).0, "S");
}

#[test]
fn swagger_ui_mit_eingebetteter_beschreibung() {
    // NestJS
    let url = http_site(&[
        ("/api", r#"<html><script src="./api/swagger-ui-init.js"></script></html>"#),
        ("/api/swagger-ui-init.js", r#"let url = window.location.search; let options = { "swaggerDoc": {"openapi":"3.0.0","info":{"title":"N"},"servers":[],"paths":{"/a":{"get":{}}}}, "customOptions": {} };"#),
    ]);
    assert_eq!(imported(&format!("{url}/api")), ("N".into(), url));
}

#[test]
fn swagger_ui_nimmt_die_adresse_des_links_als_base_url() {
    // Hinter einem Proxy nennt die Beschreibung oft einen internen Namen; der Pfad bleibt.
    let url = http_site(&[
        ("/swagger-ui/", r#"<html><script src="./swagger-initializer.js"></script></html>"#),
        ("/swagger-ui/swagger-initializer.js", r#"SwaggerUIBundle({ url: "/v3/api-docs" });"#),
        ("/v3/api-docs", r#"{"openapi":"3.0.1","info":{"title":"P"},"servers":[{"url":"http://intern:9000/api"}],"paths":{"/a":{"get":{}}}}"#),
    ]);
    assert_eq!(imported(&format!("{url}/swagger-ui/")).1, format!("{url}/api"));
}

#[test]
fn swagger_ui_mit_fremder_beschreibung_behaelt_deren_server() {
    let api_host = http_site(&[("/spec.json", r#"{"openapi":"3.0.1","info":{"title":"E"},"servers":[{"url":"/v2"}],"paths":{"/a":{"get":{}}}}"#)]);
    let page: &'static str = format!("<script>SwaggerUIBundle({{ url: '{api_host}/spec.json' }})</script>").leak();
    let url = http_site(vec![("/docs", page)].leak());
    assert_eq!(imported(&format!("{url}/docs")).1, format!("{api_host}/v2"));
}

#[test]
fn seite_ohne_beschreibung() {
    let url = http_site(&[("/", "<html><body>Hallo</body></html>")]);
    assert!(api::import(&url).unwrap_err().starts_with("err.api_spec"));
}

#[test]
fn drag_paths_accepts_only_existing_absolute_paths() {
    let here = env!("CARGO_MANIFEST_DIR").to_string();
    assert_eq!(files::drag_paths(std::slice::from_ref(&here)).unwrap(), vec![PathBuf::from(&here)]);
    assert!(files::drag_paths(&[]).is_err());
    assert!(files::drag_paths(&["Cargo.toml".into()]).is_err());
    assert!(files::drag_paths(&[here.clone(), format!("{here}/gibt-es-nicht")]).is_err());
}

#[test]
fn passwoerter_stehen_verschluesselt_in_der_datei() {
    let key = || Some([7u8; 32]);
    // Auch was wie ein Variablenverweis oder ein Anmeldeverfahren aussieht, ist hier ein Passwort.
    let plain = serde_json::json!({"passwords":{"items":[
        {"key":"1","value":"geheim","title":"Mail","user":"ich"},
        {"key":"2","value":"{{auch-geheim}}","title":"Bank"},
        {"key":"3","value":"token","title":"Wiki"}]}});
    let mut stored = plain.clone();
    assert!(secrets::seal(&mut stored, &serde_json::Value::Null, key));
    for i in 0..3 {
        let value = stored["passwords"]["items"][i]["value"].as_str().unwrap();
        assert!(value.starts_with("enc:v1:"), "{value}");
    }

    let mut loaded = stored.clone();
    secrets::open(&mut loaded, key);
    assert_eq!(loaded, plain);

    // Ohne Schlüssel bleibt Gespeichertes erhalten, auch nach dem Löschen eines früheren Eintrags
    let mut locked = stored.clone();
    secrets::open(&mut locked, || None);
    locked["passwords"]["items"].as_array_mut().unwrap().remove(0);
    assert!(secrets::seal(&mut locked, &stored, || None));
    assert_eq!(locked["passwords"]["items"].as_array().unwrap()[..], stored["passwords"]["items"].as_array().unwrap()[1..]);

    // Ohne Schlüssel kommt kein neuer Klartext in die Datei
    let mut new = plain.clone();
    assert!(!secrets::seal(&mut new, &serde_json::Value::Null, || None));
    assert_eq!(new["passwords"]["items"][0]["value"], "");
}

#[test]
fn verbindungsverlauf_verschluesselt_die_passwoerter() {
    let key = || Some([7u8; 32]);
    // Auch was wie ein Verweis auf eine Variable aussieht, ist hier ein Passwort.
    let plain = serde_json::json!({"postgres":{"host":"db","history":[
        {"key":"a","host":"db","value":"{{geheim}}"},
        {"key":"b","host":"db","value":"token"},
        {"key":"c","host":"db"}]}});
    let mut stored = plain.clone();
    assert!(secrets::seal(&mut stored, &serde_json::Value::Null, key));
    for i in 0..2 {
        let value = stored["postgres"]["history"][i]["value"].as_str().unwrap();
        assert!(value.starts_with("enc:v1:"), "{value}");
    }
    assert!(stored["postgres"]["history"][2].get("value").is_none());

    let mut loaded = stored.clone();
    secrets::open(&mut loaded, key);
    assert_eq!(loaded, plain);

    // Ohne Schlüssel bleibt Gespeichertes erhalten, auch in geänderter Reihenfolge
    let mut locked = stored.clone();
    secrets::open(&mut locked, || None);
    locked["postgres"]["history"].as_array_mut().unwrap().swap(0, 1);
    assert!(secrets::seal(&mut locked, &stored, || None));
    assert_eq!(locked["postgres"]["history"][0], stored["postgres"]["history"][1]);

    // Ohne Schlüssel kommt kein neuer Klartext in die Datei, ein gespeicherter Wert bleibt
    let mut new = plain.clone();
    assert!(!secrets::seal(&mut new, &stored, || None));
    assert_eq!(new, stored);
}

fn zustand(dir: &std::path::Path) -> String {
    fs::read_to_string(dir.join("zustand.json")).unwrap()
}

#[test]
fn master_passwort_verschluesselt_die_eintraege() {
    let tmp = Tmp::new();
    let dir = tmp.0.join("daten");
    let key = || Some([7u8; 32]);
    let items = serde_json::json!([{"key":"1","title":"Bank","user":"ich","value":"geheim"}]);
    let state = serde_json::json!({"view":"ports","passwords":{"current":"1","items":items}});
    assert!(secrets::save_state(&dir, state.clone(), key).unwrap());
    assert!(!secrets::is_protected(&dir).unwrap());
    assert!(secrets::set_password(&dir, "", "", key).unwrap_err().starts_with("err.access_empty"));

    // Danach steht nichts mehr lesbar auf der Platte, auch Titel und Benutzername nicht
    secrets::set_password(&dir, "", "erstes", key).unwrap();
    let vault = fs::read_to_string(dir.join("tresor.json")).unwrap();
    for text in ["Bank", "geheim", "erstes"] {
        assert!(!vault.contains(text) && !zustand(&dir).contains(text), "{text}");
    }
    // Die Oberfläche kann beim Speichern keine Einträge an den Tresor vorbei schreiben
    secrets::save_state(&dir, state.clone(), key).unwrap();
    assert!(!zustand(&dir).contains("Bank"));
    assert!(secrets::load_state(&dir, key).unwrap().unwrap().pointer("/passwords/items").is_none());

    // Ohne Schlüsselbund, nur mit dem richtigen Passwort
    assert!(secrets::unlock(&dir, "falsch", || None).err().unwrap().starts_with("err.access_wrong"));
    let (open, loaded) = secrets::unlock(&dir, "erstes", || None).unwrap();
    assert_eq!(loaded, items);
    let changed = serde_json::json!([{"key":"2","title":"Wiki","value":"neu"}]);
    secrets::save_entries(&dir, &open, &changed).unwrap();

    assert!(secrets::set_password(&dir, "falsch", "zweites", key).is_err());
    secrets::set_password(&dir, "erstes", "zweites", key).unwrap();
    assert!(secrets::unlock(&dir, "erstes", key).is_err());
    assert_eq!(secrets::unlock(&dir, "zweites", key).unwrap().1, changed);

    // Entfernen: nur mit Passwort und Schlüsselbund, sonst bleibt der Tresor
    assert!(secrets::remove_password(&dir, "erstes", key).is_err());
    assert!(secrets::remove_password(&dir, "zweites", || None).unwrap_err().starts_with("err.keychain"));
    assert!(secrets::is_protected(&dir).unwrap());
    assert_eq!(secrets::remove_password(&dir, "zweites", key).unwrap(), changed);
    assert!(!secrets::is_protected(&dir).unwrap());
    assert!(zustand(&dir).contains("enc:v1:") && !zustand(&dir).contains("\"neu\""));
    assert_eq!(secrets::load_state(&dir, key).unwrap().unwrap()["passwords"]["items"], changed);
    // Ein Speichern ohne Einträge (noch nicht an die Oberfläche übergeben) löscht sie nicht
    secrets::save_state(&dir, serde_json::json!({"passwords":{}}), key).unwrap();
    assert_eq!(secrets::load_state(&dir, key).unwrap().unwrap()["passwords"]["items"], changed);
}

#[test]
fn alte_zugangssperre_wird_zum_tresor() {
    let tmp = Tmp::new();
    let dir = tmp.0.join("daten");
    let key = || Some([7u8; 32]);
    let items = serde_json::json!([{"key":"1","title":"Bank","value":"geheim"}]);
    secrets::save_state(&dir, serde_json::json!({"passwords":{"items":items}}), key).unwrap();
    // Argon2-Hash von „alt“, wie ihn die frühere Version geschrieben hat
    use argon2::password_hash::{PasswordHasher, SaltString};
    let salt = SaltString::from_b64("c29tZXNhbHQxMjM0").unwrap();
    let hash = argon2::Argon2::default().hash_password(b"alt", &salt).unwrap().to_string();
    fs::write(dir.join("zugang.hash"), hash).unwrap();
    assert!(secrets::is_protected(&dir).unwrap());

    assert!(secrets::unlock(&dir, "falsch", key).is_err());
    // Nicht entschlüsselbare Einträge werden nicht übernommen, alles bleibt wie es ist
    assert!(secrets::unlock(&dir, "alt", || None).err().unwrap().starts_with("err.access_sealed"));
    assert!(dir.join("zugang.hash").exists() && !dir.join("tresor.json").exists());

    assert_eq!(secrets::unlock(&dir, "alt", key).unwrap().1, items);
    assert!(!dir.join("zugang.hash").exists() && !zustand(&dir).contains("Bank"));
    assert_eq!(secrets::unlock(&dir, "alt", key).unwrap().1, items);

    // Ein beschädigter Tresor öffnet nichts und wird nicht überschrieben
    fs::write(dir.join("tresor.json"), "kaputt").unwrap();
    assert!(secrets::unlock(&dir, "alt", key).err().unwrap().starts_with("err.vault"));
    assert!(secrets::set_password(&dir, "alt", "neu", key).is_err());
}

/// Anfrage an preview::write_image: Länge, Angaben als JSON, Bilddaten.
fn bild_anfrage(path: &str, expected: Option<f64>, bytes: &[u8]) -> Vec<u8> {
    let head = serde_json::json!({ "path": path, "expected": expected }).to_string();
    [&(head.len() as u32).to_le_bytes()[..], head.as_bytes(), bytes].concat()
}

#[test]
fn vorschau_liest_und_ueberschreibt_bilder() {
    let t = Tmp::new();
    let f = t.s("a/bild.JPG");
    fs::write(&f, [0xff, 0xd8, 0xff, 1]).unwrap();
    let read = preview::read_image(&f).unwrap();
    let mtime = f64::from_le_bytes(read[..8].try_into().unwrap());
    assert_eq!(&read[8..], &[0xff, 0xd8, 0xff, 1]);
    let stale = preview::write_image(&bild_anfrage(&f, Some(mtime - 5000.0), &[0xff, 0xd8, 0xff, 2]));
    assert_eq!(stale.unwrap_err(), "err.changed_on_disk");
    let saved = preview::write_image(&bild_anfrage(&f, Some(mtime), &[0xff, 0xd8, 0xff, 2, 3])).unwrap();
    assert_eq!((saved.size, fs::read(&f).unwrap()), (5, vec![0xff, 0xd8, 0xff, 2, 3]));
    assert_eq!(fs::read_dir(t.p("a")).unwrap().count(), 1, "keine Zwischendatei übrig");
}

#[test]
fn vorschau_lehnt_unpassende_bilder_ab() {
    let t = Tmp::new();
    let png = b"\x89PNG\r\n\x1a\n";
    let animated = [&png[..], &[0, 0, 0, 0], b"acTL", &[0, 0, 0, 0]].concat();
    fs::write(t.p("a/film.png"), animated).unwrap();
    fs::write(t.p("a/falsch.png"), [0xff, 0xd8, 0xff]).unwrap();
    fs::write(t.p("a/notiz.txt"), png).unwrap();
    for name in ["a/film.png", "a/falsch.png", "a/notiz.txt"] {
        assert_eq!(preview::read_image(&t.s(name)).unwrap_err(), "err.not_image", "{name}");
    }
    for (name, bytes) in [("a/notiz.txt", &png[..]), ("a/falsch.png", &b"text"[..])] {
        let done = preview::write_image(&bild_anfrage(&t.s(name), None, bytes));
        assert_eq!(done.unwrap_err(), "err.not_image", "{name}");
    }
    assert!(preview::write_image(&[9, 0, 0, 0]).is_err());
    fs::write(t.p("a/klein.png"), png).unwrap();
    let huge = [&png[..], &vec![0; preview::MAX_IMAGE as usize]].concat();
    let done = preview::write_image(&bild_anfrage(&t.s("a/klein.png"), None, &huge));
    assert_eq!(done.unwrap_err(), "err.image_too_big");
    assert_eq!(fs::read(t.p("a/klein.png")).unwrap(), png);
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(t.p("a/notiz.txt"), t.p("b/link.png")).unwrap();
        assert_eq!(preview::read_image(&t.s("b/link.png")).unwrap_err(), "err.not_image");
    }
    assert_eq!(fs::read(t.p("a/notiz.txt")).unwrap(), png);
}

#[test]
fn preview_page_serves_only_its_folder() {
    let t = Tmp::new();
    let folder = t.0.join("a");
    fs::write(folder.join("my app.js"), "go()").unwrap();
    fs::write(t.0.join("secret.txt"), "x").unwrap();
    let page = preview::Page { folder: folder.clone(), name: "index.html".into(), html: "<p>neu</p>".into() };

    let (mime, body) = preview::page_file(&page, "/index.html").unwrap();
    assert_eq!((mime, body.as_slice()), ("text/html; charset=utf-8", &b"<p>neu</p>"[..]));
    let (mime, body) = preview::page_file(&page, "/my%20app.js").unwrap();
    assert_eq!((mime, body.as_slice()), ("text/javascript", &b"go()"[..]));

    for outside in ["/../secret.txt", "/..%2Fsecret.txt", "/%2e%2e/secret.txt", "/missing.js"] {
        assert!(preview::page_file(&page, outside).is_none(), "{outside}");
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(t.0.join("secret.txt"), folder.join("link.txt")).unwrap();
        assert!(preview::page_file(&page, "/link.txt").is_none());
    }
}

#[test]
fn browser_adresszeile() {
    let open = |input: &str| harbormaster::browser::address(input).map(|u| u.to_string());
    assert_eq!(open(" example.com/a?b=1 ").unwrap(), "https://example.com/a?b=1");
    assert_eq!(open("localhost:3000").unwrap(), "http://localhost:3000/");
    assert_eq!(open("127.0.0.1/x").unwrap(), "http://127.0.0.1/x");
    assert_eq!(open("nas:8080").unwrap(), "https://nas:8080/");
    assert_eq!(open("http://example.com").unwrap(), "http://example.com/");
    assert_eq!(open("rust tauri").unwrap(), "https://duckduckgo.com/?q=rust+tauri");
    for bad in ["", "file:///etc/passwd", "tauri://localhost/", "http://tauri.localhost/"] {
        assert!(open(bad).is_err(), "{bad}");
    }
}

#[test]
fn browser_sperrt_die_protokolle_der_app() {
    let allowed = |u: &str| harbormaster::browser::allowed(&url::Url::parse(u).unwrap());
    for good in ["https://example.com/", "http://localhost:8080/", "about:blank", "data:text/plain,a"] {
        assert!(allowed(good), "{good}");
    }
    for bad in ["tauri://localhost/", "asset://localhost/x", "preview://localhost/x", "ipc://localhost/x", "file:///x", "http://preview.localhost/x", "https://TAURI.localhost./"] {
        assert!(!allowed(bad), "{bad}");
    }
}

/// Baut eine Word-Datei aus den genannten Teilen.
fn docx_datei(path: &std::path::Path, parts: &[(&str, &[u8])]) {
    use std::io::Write;
    let mut zip = zip::ZipWriter::new(fs::File::create(path).unwrap());
    for (name, data) in parts {
        zip.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
        zip.write_all(data).unwrap();
    }
    zip.finish().unwrap();
}

fn word(root: &str, inner: &str) -> String {
    format!(r#"<?xml version="1.0"?><w:{root} xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">{inner}</w:{root}>"#)
}

#[test]
fn docx_wird_zu_html() {
    let t = Tmp::new();
    let item = |num: u8, level: u8, text: &str| format!(r#"<w:p><w:pPr><w:numPr><w:ilvl w:val="{level}"/><w:numId w:val="{num}"/></w:numPr></w:pPr><w:r><w:t>{text}</w:t></w:r></w:p>"#);
    let body = [
        r#"<w:body><w:p><w:pPr><w:pStyle w:val="berschrift1"/></w:pPr><w:r><w:t>Titel</w:t></w:r></w:p>"#,
        r#"<w:p><w:r><w:rPr><w:b/><w:i w:val="0"/></w:rPr><w:t xml:space="preserve">fett </w:t></w:r><w:hyperlink><w:r><w:t>&lt;script&gt;x()&lt;/script&gt;</w:t></w:r></w:hyperlink><w:del><w:r><w:t>weg</w:t></w:r></w:del><w:r><w:br/><w:t>neu</w:t></w:r></w:p>"#,
        &item(1, 0, "eins"), &item(2, 1, "Punkt"), &item(1, 0, "zwei"),
        r#"<w:tbl><w:tr><w:tc><w:tcPr><w:gridSpan w:val="2"/></w:tcPr><w:p><w:r><w:t>Zelle</w:t></w:r></w:p></w:tc></w:tr></w:tbl>"#,
        &item(1, 0, "drei"),
        r#"<w:p><w:r><w:drawing><a:blip r:embed="rId1"/></w:drawing></w:r></w:p></w:body>"#,
    ]
    .concat();
    let styles = word("styles", r#"<w:style w:styleId="berschrift1"><w:name w:val="heading 1"/></w:style>"#);
    let numbering = word(
        "numbering",
        r#"<w:abstractNum w:abstractNumId="0"><w:lvl w:ilvl="0"><w:numFmt w:val="decimal"/></w:lvl></w:abstractNum><w:abstractNum w:abstractNumId="1"><w:lvl w:ilvl="1"><w:numFmt w:val="bullet"/></w:lvl></w:abstractNum><w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num><w:num w:numId="2"><w:abstractNumId w:val="1"/></w:num>"#,
    );
    let rels = r#"<Relationships><Relationship Id="rId1" Target="media/bild.png"/></Relationships>"#;
    docx_datei(
        &t.p("a/x.docx"),
        &[
            ("word/document.xml", word("document", &body).as_bytes()),
            ("word/styles.xml", styles.as_bytes()),
            ("word/numbering.xml", numbering.as_bytes()),
            ("word/_rels/document.xml.rels", rels.as_bytes()),
            ("word/media/bild.png", b"\x89PNG\r\n\x1a\n"),
        ],
    );
    assert_eq!(
        docx::to_html(&t.s("a/x.docx")).unwrap(),
        concat!(
            "<h1>Titel</h1>",
            "<p><strong>fett </strong>&lt;script&gt;x()&lt;/script&gt;<br>neu</p>",
            "<ol start=\"1\"><li>eins<ul><li>Punkt</li></ul></li><li>zwei</li></ol>",
            "<table><tr><td colspan=\"2\"><p>Zelle</p></td></tr></table>",
            "<ol start=\"3\"><li>drei</li></ol>",
            "<p><img alt=\"\" src=\"data:image/png;base64,iVBORw0KGgo=\"></p>",
        )
    );
}

#[test]
fn docx_weist_anderes_ab() {
    let t = Tmp::new();
    fs::write(t.p("a/text.docx"), "kein Zip").unwrap();
    docx_datei(&t.p("a/leer.docx"), &[("anderes.txt", b"x")]);
    docx_datei(&t.p("a/kaputt.docx"), &[("word/document.xml", b"<w:document>")]);
    let tief = word("document", &format!("<w:body>{}{}</w:body>", "<w:sdt>".repeat(100_000), "</w:sdt>".repeat(100_000)));
    docx_datei(&t.p("a/tief.docx"), &[("word/document.xml", tief.as_bytes())]);
    for name in ["a/text.docx", "a/leer.docx", "a/kaputt.docx"] {
        assert_eq!(docx::to_html(&t.s(name)).unwrap_err(), "err.not_docx", "{name}");
    }
    assert_eq!(docx::to_html(&t.s("a/tief.docx")).unwrap(), "");
    let gross = vec![b' '; docx::MAX_XML as usize + 1];
    docx_datei(&t.p("a/gross.docx"), &[("word/document.xml", &gross)]);
    assert_eq!(docx::to_html(&t.s("a/gross.docx")).unwrap_err(), "err.docx_too_big");
    // Auch zu viele Elemente heißen „zu groß“, nicht „unlesbar“.
    let viele = word("document", &format!("<w:body>{}</w:body>", "<a/>".repeat(3_000_000)));
    docx_datei(&t.p("a/viele.docx"), &[("word/document.xml", viele.as_bytes())]);
    assert_eq!(docx::to_html(&t.s("a/viele.docx")).unwrap_err(), "err.docx_too_big");
}

fn stueck(r: Option<usize>, text: &str) -> docx_edit::Run {
    docx_edit::Run { r, text: text.into(), ..Default::default() }
}

fn block(id: Option<usize>, kind: &str, runs: Vec<docx_edit::Run>) -> docx_edit::Block {
    docx_edit::Block { id, from: None, kind: kind.into(), runs }
}

fn teil(path: &std::path::Path, name: &str) -> String {
    use std::io::Read;
    let mut out = String::new();
    zip::ZipArchive::new(fs::File::open(path).unwrap()).unwrap().by_name(name).unwrap().read_to_string(&mut out).unwrap();
    out
}

/// Drei Absätze (der zweite mit Link, also gesperrt) und ein Abschnittswechsel.
fn zum_bearbeiten(t: &Tmp) -> String {
    let body = concat!(
        r#"<w:body><w:p><w:pPr><w:jc w:val="center"/></w:pPr><w:r><w:rPr><w:color w:val="FF0000"/></w:rPr><w:t>Rot</w:t></w:r></w:p>"#,
        r#"<w:p><w:hyperlink><w:r><w:t>Link</w:t></w:r></w:hyperlink></w:p>"#,
        r#"<w:p><w:r><w:t>eins</w:t></w:r></w:p><w:p><w:bookmarkStart w:id="0" w:name="m"/><w:r><w:t>zwei</w:t></w:r><w:bookmarkEnd w:id="0"/></w:p>"#,
        r#"<w:sectPr/></w:body>"#,
    );
    docx_datei(
        &t.p("a/e.docx"),
        &[
            ("[Content_Types].xml", b"<Types></Types>"),
            ("word/document.xml", word("document", body).as_bytes()),
            ("word/_rels/document.xml.rels", b"<Relationships></Relationships>"),
            ("word/header1.xml", b"<kopf/>"),
        ],
    );
    t.s("a/e.docx")
}

#[test]
fn docx_unveraendert_bleibt_unberuehrt() {
    let t = Tmp::new();
    let path = zum_bearbeiten(&t);
    let before = fs::read(&path).unwrap();
    let opened = docx_edit::open(&path).unwrap();
    assert!(opened.html.contains("<div class=\"docx-p locked\">Link</div>"));
    let blocks = [block(Some(0), "p", vec![stueck(Some(0), "Rot")]), block(Some(1), "p", vec![stueck(Some(1), "eins")]), block(Some(2), "p", vec![stueck(Some(2), "zwei")])];
    docx_edit::save(&path, &blocks, opened.mtime).unwrap();
    assert_eq!(fs::read(&path).unwrap(), before);
}

#[test]
fn docx_aenderungen_behalten_den_rest() {
    let t = Tmp::new();
    let path = zum_bearbeiten(&t);
    let opened = docx_edit::open(&path).unwrap();
    let fett = docx_edit::Run { b: true, ..stueck(Some(0), "Blau & <grün>\tx\ny") };
    let blocks = [
        block(Some(0), "p", vec![fett]),
        block(Some(1), "h1", vec![stueck(Some(1), "eins")]),
        block(None, "ul", vec![stueck(None, "neu")]),
        block(None, "ol", vec![stueck(None, "Nummer")]),
    ];
    docx_edit::save(&path, &blocks, opened.mtime).unwrap();
    let file = t.p("a/e.docx");
    let body = teil(&file, "word/document.xml");
    assert!(body.contains(r#"<w:pPr><w:jc w:val="center"/></w:pPr><w:r><w:rPr><w:b/><w:bCs/><w:color w:val="FF0000"/></w:rPr><w:t xml:space="preserve">Blau &amp; &lt;grün&gt;</w:t><w:tab/>"#), "{body}");
    assert!(body.contains("<w:hyperlink><w:r><w:t>Link</w:t></w:r></w:hyperlink>"));
    // Der gelöschte Absatz lässt sein Lesezeichen zurück.
    assert!(!body.contains("zwei") && body.contains("w:name=\"m\"") && body.contains("<w:sectPr/>"));
    assert_eq!(teil(&file, "word/header1.xml"), "<kopf/>");
    assert!(teil(&file, "[Content_Types].xml").contains("/word/numbering.xml"));
    assert!(teil(&file, "word/_rels/document.xml.rels").contains("numbering.xml"));
    let html = docx::to_html(&path).unwrap();
    assert!(html.contains("<h1>eins</h1><ul><li>neu</li></ul><ol start=\"1\"><li>Nummer</li></ol>"), "{html}");
}

#[test]
fn docx_speichern_weist_falsches_ab() {
    let t = Tmp::new();
    let path = zum_bearbeiten(&t);
    let before = fs::read(&path).unwrap();
    let mtime = docx_edit::open(&path).unwrap().mtime;
    let alle = || (0..3).map(|i| block(Some(i), "p", vec![stueck(None, "x")])).collect::<Vec<_>>();
    assert_eq!(docx_edit::save(&path, &alle(), mtime - 5000.0).unwrap_err(), "err.docx_changed");
    // Der erste Absatz und der nach einem gesperrten dürfen nicht verschwinden.
    for weg in [0, 1] {
        let mut blocks = alle();
        blocks.remove(weg);
        assert!(docx_edit::save(&path, &blocks, mtime).is_err());
    }
    let mut falsch = alle();
    falsch[0].runs = vec![stueck(Some(99), "x")];
    assert!(docx_edit::save(&path, &falsch, mtime).is_err());
    falsch = alle();
    falsch.swap(0, 1);
    assert!(docx_edit::save(&path, &falsch, mtime).is_err());
    assert_eq!(fs::read(&path).unwrap(), before);
}

#[test]
fn docx_neuer_punkt_setzt_die_liste_fort() {
    let t = Tmp::new();
    let path = zum_bearbeiten(&t);
    let speichern = |zweiter: &str, dritter: &str| {
        let mtime = docx_edit::open(&path).unwrap().mtime;
        let blocks = [block(Some(0), "p", vec![stueck(Some(0), "Rot")]), block(Some(1), zweiter, vec![stueck(Some(1), "eins")]), block(Some(2), dritter, vec![stueck(Some(2), "zwei")])];
        docx_edit::save(&path, &blocks, mtime).unwrap();
    };
    speichern("ol", "p");
    speichern("ol", "ol");
    let html = docx::to_html(&path).unwrap();
    assert!(html.contains("<ol start=\"1\"><li>eins</li><li>zwei</li></ol>"), "{html}");
}

fn mit_liste(t: &Tmp, body: &str, numbering: &str) -> String {
    docx_datei(
        &t.p("a/l.docx"),
        &[
            ("[Content_Types].xml", b"<Types></Types>"),
            ("word/document.xml", word("document", &format!("<w:body>{body}</w:body>")).as_bytes()),
            ("word/numbering.xml", word("numbering", numbering).as_bytes()),
        ],
    );
    t.s("a/l.docx")
}

#[test]
fn docx_listen_passen_zur_datei() {
    let t = Tmp::new();
    // numId 1 zeigt kein Zeichen, numId 2 ist eine Aufzählung.
    let numbering = concat!(
        r#"<w:abstractNum w:abstractNumId="0"><w:lvl w:ilvl="0"><w:numFmt w:val="none"/></w:lvl></w:abstractNum>"#,
        r#"<w:abstractNum w:abstractNumId="1"><w:lvl w:ilvl="0"><w:numFmt w:val="bullet"/></w:lvl></w:abstractNum>"#,
        r#"<w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num><w:num w:numId="2"><w:abstractNumId w:val="1"/></w:num>"#,
        r#"<w:numIdMacAtCleanup w:val="1"/>"#,
    );
    let body = concat!(
        r#"<w:p><w:r><w:t>a</w:t></w:r></w:p>"#,
        r#"<w:p><w:pPr><w:numPr><w:ilvl w:val="1"/><w:numId w:val="2"/></w:numPr></w:pPr><w:r><w:t>b</w:t></w:r></w:p>"#,
    );
    let path = mit_liste(&t, body, numbering);
    let mtime = docx_edit::open(&path).unwrap().mtime;
    let blocks = [block(Some(0), "ul", vec![stueck(Some(0), "a")]), block(Some(1), "ol", vec![stueck(Some(1), "b")])];
    docx_edit::save(&path, &blocks, mtime).unwrap();
    let file = t.p("a/l.docx");
    assert!(teil(&file, "word/document.xml").contains(r#"<w:numId w:val="2"/>"#));
    let numbering = teil(&file, "word/numbering.xml");
    assert!(numbering.find(r#"<w:num w:numId="3">"#).unwrap() < numbering.find("<w:numIdMacAtCleanup").unwrap(), "{numbering}");
    // Auch auf der zweiten Ebene bleibt es eine Nummerierung.
    let html = docx_edit::open(&path).unwrap().html;
    assert!(html.contains(r#"data-kind="ol" data-level="1""#), "{html}");
}

#[test]
fn docx_lesezeichen_bleiben_an_ihrem_text() {
    let t = Tmp::new();
    // Lesezeichen um "Welt", das Ende in Langform; w14:shadow darf nicht nach vorn rutschen.
    let body = concat!(
        r#"<w:p><w:r><w:rPr><w:color w:val="FF0000"/><w14:shadow xmlns:w14="urn:w14"/></w:rPr><w:t xml:space="preserve">Hallo </w:t></w:r>"#,
        r#"<w:bookmarkStart w:id="0" w:name="m"/><w:r><w:t>Welt</w:t></w:r><w:bookmarkEnd w:id="0"></w:bookmarkEnd><w:r><w:t>!</w:t></w:r></w:p>"#,
    );
    let path = mit_liste(&t, body, "");
    let file = t.p("a/l.docx");
    let mtime = docx_edit::open(&path).unwrap().mtime;
    let blocks = [block(Some(0), "p", vec![stueck(Some(0), "Guten Tag, "), stueck(Some(1), "Welt"), stueck(Some(2), "!")])];
    docx_edit::save(&path, &blocks, mtime).unwrap();
    let xml = teil(&file, "word/document.xml");
    let start = xml.find("<w:bookmarkStart").unwrap();
    let end = xml.find("<w:bookmarkEnd").unwrap();
    let inside = &xml[start..end];
    assert!(inside.contains(">Welt<") && !inside.contains("Tag") && !inside.contains('!'), "{xml}");
    assert!(xml.find("<w:color").unwrap() < xml.find("<w14:shadow").unwrap(), "{xml}");

    // Enter am Absatzanfang: das Lesezeichen geht mit dem Text.
    let mtime = docx_edit::open(&path).unwrap().mtime;
    let neu = docx_edit::Block { from: Some(0), ..block(None, "p", vec![stueck(Some(0), "Guten Tag, "), stueck(Some(1), "Welt"), stueck(Some(2), "!")]) };
    docx_edit::save(&path, &[block(Some(0), "p", vec![]), neu], mtime).unwrap();
    let xml = teil(&file, "word/document.xml");
    assert!(xml.find("<w:bookmarkStart").unwrap() > xml.find("</w:p>").unwrap(), "{xml}");
}

fn excel_datei(t: &Tmp, sheet: &str) -> String {
    let main = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
    let rel = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    let workbook = format!(r#"<workbook xmlns="{main}" xmlns:r="{rel}"><sheets><sheet name="Eins" sheetId="1" r:id="rId1"/></sheets></workbook>"#);
    let rels = format!(r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="{rel}/worksheet" Target="worksheets/sheet1.xml"/><Relationship Id="rId2" Type="{rel}/calcChain" Target="calcChain.xml"/></Relationships>"#);
    let types = r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Override PartName="/xl/calcChain.xml" ContentType="x"/></Types>"#;
    let strings = format!(r#"<sst xmlns="{main}"><si><t>Name</t></si><si><r><t>Ro</t></r><r><t>t</t></r></si></sst>"#);
    let styles = format!(r#"<styleSheet xmlns="{main}"><cellXfs><xf numFmtId="0"/><xf numFmtId="14"/><xf numFmtId="10"/></cellXfs></styleSheet>"#);
    let sheet = format!(r#"<worksheet xmlns="{main}">{sheet}</worksheet>"#);
    docx_datei(
        &t.p("a/x.xlsx"),
        &[
            ("[Content_Types].xml", types.as_bytes()),
            ("xl/workbook.xml", workbook.as_bytes()),
            ("xl/_rels/workbook.xml.rels", rels.as_bytes()),
            ("xl/sharedStrings.xml", strings.as_bytes()),
            ("xl/styles.xml", styles.as_bytes()),
            ("xl/worksheets/sheet1.xml", sheet.as_bytes()),
            ("xl/calcChain.xml", b"<calcChain/>"),
            ("xl/media/bild.bin", b"bleibt"),
        ],
    );
    t.s("a/x.xlsx")
}

const BLATT: &str = r#"<dimension ref="A1:C2"/><sheetData><row r="1" spans="1:3"><c r="A1" t="s"><v>0</v></c><c r="B1" t="s"><v>1</v></c></row><row r="2"><c r="A2" s="1"><v>45658</v></c><c r="B2" s="2"><v>0.25</v></c><c r="C2"><f>B2*2</f><v>0.5</v></c><c r="D2"><f>C2+1</f><v></v></c></row></sheetData><mergeCells><mergeCell ref="A4:B4"/></mergeCells>"#;

fn zelle(opened: &xlsx::Opened, row: u32, col: u32) -> Option<&xlsx::Cell> {
    opened.sheets[0].cells.iter().find(|c| c.row == row && c.col == col)
}

fn text(opened: &xlsx::Opened, row: u32, col: u32) -> &str {
    zelle(opened, row, col).map_or("", |c| c.text.as_str())
}

fn aenderung(row: u32, col: u32, value: &str) -> xlsx_edit::Change {
    xlsx_edit::Change { sheet: 0, row, col, value: value.into() }
}

#[test]
fn xlsx_wird_gelesen() {
    let t = Tmp::new();
    let opened = xlsx::open(&excel_datei(&t, BLATT)).unwrap();
    assert_eq!(opened.sheets[0].name, "Eins");
    assert_eq!((text(&opened, 0, 0), text(&opened, 0, 1)), ("Name", "Rot"));
    assert_eq!((text(&opened, 1, 0), text(&opened, 1, 1), text(&opened, 1, 2)), ("2025-01-01", "25%", "0.5"));
    assert_eq!(zelle(&opened, 1, 2).unwrap().input.as_deref(), Some("=B2*2"));
    assert_eq!(text(&opened, 1, 3), "=C2+1");
    assert_eq!(opened.sheets[0].merges, [[3, 0, 1, 2]]);
}

#[test]
fn xlsx_zeigt_viele_zeilen() {
    let t = Tmp::new();
    let data: String = (1..=50_000).map(|r| format!(r#"<row r="{r}"><c r="A{r}"><v>{r}</v></c></row>"#)).collect();
    let opened = xlsx::open(&excel_datei(&t, &format!("<sheetData>{data}</sheetData>"))).unwrap();
    assert_eq!(text(&opened, 49_999, 0), "50000");
    assert_eq!((opened.sheets[0].rows, opened.sheets[0].truncated), (50_020, false));
}

#[test]
fn xlsx_zeigt_viele_spalten() {
    let t = Tmp::new();
    let data = r#"<sheetData><row r="1"><c r="CW1"><v>101</v></c><c r="XFD1"><v>7</v></c></row></sheetData>"#;
    let opened = xlsx::open(&excel_datei(&t, data)).unwrap();
    assert_eq!((text(&opened, 0, 100), text(&opened, 0, 16_383)), ("101", "7"));
    assert_eq!((opened.sheets[0].cols, opened.sheets[0].truncated), (16_384, false));
}

#[test]
fn xlsx_kuerzt_nur_ganze_zeilen() {
    let t = Tmp::new();
    // 3 Zellen je Zeile, damit die Grenze mitten in einer Zeile liegt.
    let total = xlsx::MAX_CELLS / 3 + 10;
    let data: String = (1..=total).map(|r| format!(r#"<row r="{r}"><c><v>1</v></c><c><v>2</v></c><c><v>3</v></c></row>"#)).collect();
    let opened = xlsx::open(&excel_datei(&t, &format!("<sheetData>{data}</sheetData>"))).unwrap();
    let sheet = &opened.sheets[0];
    assert!(sheet.truncated);
    assert_eq!(sheet.rows as usize, xlsx::MAX_CELLS / 3);
    assert_eq!(sheet.cells.len(), sheet.rows as usize * 3);
}

#[test]
fn xlsx_speichert_nur_geaenderte_zellen() {
    let t = Tmp::new();
    let path = excel_datei(&t, BLATT);
    let before = xlsx::open(&path).unwrap();
    let changes = [
        aenderung(0, 0, "<neu> & \"alt\""),
        aenderung(1, 0, "02.02.2025"),
        aenderung(1, 1, "50%"),
        aenderung(1, 2, "007"),
        aenderung(2, 0, "1,5"),
        aenderung(4, 3, "=A3*2"),
    ];
    xlsx_edit::save(&path, &changes, before.mtime).unwrap();
    let after = xlsx::open(&path).unwrap();
    assert_eq!(text(&after, 0, 0), "<neu> & \"alt\"");
    assert_eq!(text(&after, 0, 1), "Rot");
    assert_eq!((text(&after, 1, 0), text(&after, 1, 1), text(&after, 1, 2)), ("2025-02-02", "50%", "007"));
    assert_eq!(text(&after, 2, 0), "1.5");
    assert!(zelle(&after, 2, 0).unwrap().number);
    assert_eq!(zelle(&after, 4, 3).unwrap().input.as_deref(), Some("=A3*2"));
    let mut zip = zip::ZipArchive::new(fs::File::open(&path).unwrap()).unwrap();
    // Die Formel in C2 ist weg, also auch die Rechenkette.
    assert!(zip.index_for_name("xl/calcChain.xml").is_none());
    assert!(zip.index_for_name("xl/media/bild.bin").is_some());
    let workbook = std::io::read_to_string(zip.by_name("xl/workbook.xml").unwrap()).unwrap();
    assert!(workbook.contains("fullCalcOnLoad=\"1\""), "{workbook}");
}

#[test]
fn xlsx_lehnt_ab_und_laesst_die_datei_heil() {
    let t = Tmp::new();
    let shared = r#"<sheetData><row r="1"><c r="A1"><f t="shared" ref="A1:A2" si="0">1+1</f><v>2</v></c></row></sheetData>"#;
    let path = excel_datei(&t, shared);
    let mtime = xlsx::open(&path).unwrap().mtime;
    let before = fs::read(&path).unwrap();
    assert_eq!(xlsx_edit::save(&path, &[aenderung(0, 0, "3")], mtime).unwrap_err(), "err.xlsx_locked");
    assert_eq!(xlsx_edit::save(&path, &[aenderung(u32::MAX, 0, "3")], mtime).unwrap_err(), "err.xlsx_value");
    assert_eq!(xlsx_edit::save(&path, &[aenderung(0, 1, "3")], mtime - 1000.0).unwrap_err(), "err.docx_changed");
    assert_eq!(fs::read(&path).unwrap(), before);
    fs::write(t.p("a/kein.xlsx"), "kein Zip").unwrap();
    assert_eq!(xlsx::open(&t.s("a/kein.xlsx")).unwrap_err(), "err.not_xlsx");
}

#[test]
fn xlsx_sperrt_tabellenkopf_und_matrixformel() {
    let t = Tmp::new();
    let sheet = r#"<sheetData><row r="1"><c r="A1" t="s"><v>0</v></c></row><row r="2"><c r="A2"><v>1</v></c><c r="B2"><f t="array" ref="B2:C2">A2:A3</f><v>1</v></c><c r="C2"><v>2</v></c></row></sheetData>"#;
    let path = excel_datei(&t, sheet);
    let mut zip = zip::ZipWriter::new_append(fs::OpenOptions::new().read(true).write(true).open(&path).unwrap()).unwrap();
    for (name, data) in [
        ("xl/worksheets/_rels/sheet1.xml.rels", r#"<Relationships><Relationship Id="rId1" Type="x/table" Target="../tables/table1.xml"/></Relationships>"#),
        ("xl/tables/table1.xml", r#"<table ref="A1:A2"/>"#),
    ] {
        std::io::Write::write_all(&mut { zip.start_file(name, zip::write::SimpleFileOptions::default()).unwrap(); &mut zip }, data.as_bytes()).unwrap();
    }
    zip.finish().unwrap();
    let opened = xlsx::open(&path).unwrap();
    let locked = |row, col| zelle(&opened, row, col).unwrap().locked;
    assert_eq!((locked(0, 0), locked(1, 0), locked(1, 1), locked(1, 2)), (true, false, true, true));
    for (row, col) in [(0, 0), (1, 2)] {
        assert_eq!(xlsx_edit::save(&path, &[aenderung(row, col, "neu")], opened.mtime).unwrap_err(), "err.xlsx_locked");
    }
    xlsx_edit::save(&path, &[aenderung(1, 0, "5")], opened.mtime).unwrap();
}

#[test]
fn groessengrenzen_auf_wunsch_aufheben() {
    let t = Tmp::new();
    fs::write(t.p("a/gross"), vec![b'x'; preview::MAX_TEXT as usize + 1]).unwrap();
    let read = harbormaster::forced(true, || preview::read_text(&t.s("a/gross"))).unwrap();
    assert_eq!(read.text.len(), preview::MAX_TEXT as usize + 1);
    // Die Zustimmung gilt nur für diesen einen Aufruf.
    fs::write(t.p("a/gross.bin"), vec![0; preview::MAX_TEXT as usize + 1]).unwrap();
    assert_eq!(preview::read_text(&t.s("a/gross.bin")).unwrap_err(), "err.not_text");
    assert_eq!(preview::read_text(&t.s("a/gross")).unwrap_err(), "err.too_big");

    let gross = vec![b' '; docx::MAX_XML as usize + 1];
    docx_datei(&t.p("a/gross.docx"), &[("word/document.xml", &gross)]);
    // Nicht mehr „zu groß“; der Inhalt aus Leerzeichen ist dann bloß kein XML.
    let forced = harbormaster::forced(true, || docx::to_html(&t.s("a/gross.docx")));
    assert_eq!(forced.unwrap_err(), "err.not_docx");
}

/// Zwei Folien; die Reihenfolge der Präsentation ist die umgekehrte der Dateinamen.
fn powerpoint_datei(t: &Tmp) -> String {
    let ns = r#"xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships""#;
    let rels = |inner: &str| format!(r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">{inner}</Relationships>"#);
    let presentation = format!(r#"<p:presentation {ns}><p:sldIdLst><p:sldId id="256" r:id="rId2"/><p:sldId id="257" r:id="rId1"/></p:sldIdLst></p:presentation>"#);
    let slide = |tree: &str| format!(r#"<p:sld {ns}><p:cSld><p:spTree>{tree}</p:spTree></p:cSld><p:timing/></p:sld>"#);
    let first = slide(concat!(
        r#"<p:sp><p:nvSpPr><p:nvPr><p:ph type="title"/></p:nvPr></p:nvSpPr><p:txBody><a:bodyPr/><a:p><a:pPr algn="ctr"/><a:r><a:rPr b="1"/><a:t>Hallo </a:t></a:r><a:r><a:rPr i="1"/><a:t>Welt</a:t></a:r><a:endParaRPr sz="900"/></a:p></p:txBody></p:sp>"#,
        r#"<p:grpSp><p:sp><p:txBody><a:p><a:pPr lvl="1"/><a:r><a:rPr u="sng"><a:latin typeface="X"/></a:rPr><a:t>Punkt</a:t></a:r></a:p><a:p><a:fld type="slidenum"><a:t>1</a:t></a:fld></a:p><a:p><a:endParaRPr sz="700"/></a:p></p:txBody></p:sp></p:grpSp>"#,
        r#"<p:graphicFrame><a:graphic><a:graphicData><a:tbl><a:tr><a:tc gridSpan="2"><a:txBody><a:p><a:r><a:t>Zelle</a:t></a:r></a:p></a:txBody></a:tc><a:tc hMerge="1"><a:txBody><a:p/></a:txBody></a:tc></a:tr></a:tbl></a:graphicData></a:graphic></p:graphicFrame>"#,
        r#"<p:pic><p:blipFill><a:blip r:embed="rId9"/></p:blipFill></p:pic>"#,
    ));
    let second = slide(r#"<p:sp><p:txBody><a:p><a:r><a:t>Zweite</a:t></a:r></a:p></p:txBody></p:sp>"#);
    docx_datei(
        &t.p("a/p.pptx"),
        &[
            ("ppt/presentation.xml", presentation.as_bytes()),
            ("ppt/_rels/presentation.xml.rels", rels(r#"<Relationship Id="rId1" Target="slides/slide1.xml"/><Relationship Id="rId2" Target="slides/slide2.xml"/>"#).as_bytes()),
            ("ppt/slides/slide2.xml", first.as_bytes()),
            ("ppt/slides/slide1.xml", second.as_bytes()),
            ("ppt/slides/_rels/slide2.xml.rels", rels(r#"<Relationship Id="rId9" Target="../media/bild.png"/>"#).as_bytes()),
            ("ppt/media/bild.png", b"\x89PNG\r\n\x1a\n"),
        ],
    );
    t.s("a/p.pptx")
}

fn folie(slide: usize, id: usize, text: &str) -> pptx::Change {
    pptx::Change { slide, id, text: text.into() }
}

fn absaetze(item: &pptx::Item) -> &[pptx::Para] {
    match &item.shape {
        pptx::Shape::Text { paras, .. } => paras,
        pptx::Shape::Table { rows, .. } => &rows[0][0].paras,
        _ => &[],
    }
}

#[test]
fn pptx_liefert_folien_in_reihenfolge() {
    let t = Tmp::new();
    let opened = pptx::open(&powerpoint_datei(&t)).unwrap();
    assert_eq!(opened.slides.len(), 2);
    let first = &opened.slides[0].shapes;
    assert!(matches!(first[0].shape, pptx::Shape::Text { title: true, .. }));
    assert_eq!(absaetze(&first[0])[0].text, "Hallo Welt");
    let body = absaetze(&first[1]);
    assert_eq!((body[0].id, body[0].level, body[0].locked), (1, 1, false));
    assert!(body[1].locked);
    assert!(matches!(&first[2].shape, pptx::Shape::Table { rows, .. } if rows[0].len() == 1 && rows[0][0].cols == 2));
    assert!(matches!(first[3].shape, pptx::Shape::Image { image: 0, .. }));
    assert!(opened.images[0].starts_with("data:image/png;base64,"));
    assert_eq!(absaetze(&opened.slides[1].shapes[0])[0].text, "Zweite");
}

#[test]
fn pptx_speichert_nur_geaenderten_text() {
    let t = Tmp::new();
    let path = powerpoint_datei(&t);
    let file = t.p("a/p.pptx");
    let other = teil(&file, "ppt/slides/slide1.xml");
    let mtime = pptx::open(&path).unwrap().mtime;
    // Titel, Punkt mit Zeilenumbruch, bisher leerer Absatz und Tabellenzelle.
    let changes = [folie(0, 0, "Hallo schöne <Welt>"), folie(0, 1, "Punkt\neins"), folie(0, 3, "neu"), folie(0, 4, "")];
    pptx::save(&path, &changes, mtime).unwrap();
    let xml = teil(&file, "ppt/slides/slide2.xml");
    // Der unveränderte Anfang behält sein Format, der geänderte Rest das der Stelle, an der er beginnt.
    assert!(xml.contains(r#"<a:pPr algn="ctr"/><a:r><a:rPr b="1"/><a:t>Hallo </a:t></a:r><a:r><a:rPr i="1"/><a:t>schöne &lt;Welt&gt;</a:t></a:r><a:endParaRPr sz="900"/>"#), "{xml}");
    let punkt = r#"<a:rPr u="sng"><a:latin typeface="X"/></a:rPr>"#;
    assert!(xml.contains(&format!("<a:r>{punkt}<a:t>Punkt</a:t></a:r><a:br>{punkt}</a:br><a:r>{punkt}<a:t>eins</a:t></a:r>")), "{xml}");
    assert!(xml.contains(r#"<a:r><a:rPr sz="700"/><a:t>neu</a:t></a:r><a:endParaRPr sz="700"/>"#), "{xml}");
    assert!(xml.contains("<p:timing/>") && xml.contains(r#"<a:fld type="slidenum">"#), "{xml}");
    assert_eq!(teil(&file, "ppt/slides/slide1.xml"), other);
    let opened = pptx::open(&path).unwrap();
    assert_eq!(absaetze(&opened.slides[0].shapes[0])[0].text, "Hallo schöne <Welt>");
    assert_eq!(absaetze(&opened.slides[0].shapes[1])[0].text, "Punkt\neins");
    assert_eq!(absaetze(&opened.slides[0].shapes[2])[0].text, "");
}

#[test]
fn pptx_lehnt_gesperrtes_veraltetes_und_fremdes_ab() {
    let t = Tmp::new();
    let path = powerpoint_datei(&t);
    let before = fs::read(&path).unwrap();
    let mtime = pptx::open(&path).unwrap().mtime;
    for change in [folie(0, 2, "7"), folie(0, 99, "x"), folie(9, 0, "x")] {
        assert_eq!(pptx::save(&path, &[change], mtime).unwrap_err(), "err.not_pptx");
    }
    assert_eq!(pptx::save(&path, &[folie(0, 0, "x")], mtime - 5000.0).unwrap_err(), "err.docx_changed");
    // Unveränderter Text schreibt nichts.
    pptx::save(&path, &[folie(0, 0, "Hallo Welt")], mtime).unwrap();
    assert_eq!(fs::read(&path).unwrap(), before);
    fs::write(t.p("a/kaputt.pptx"), "kein Archiv").unwrap();
    assert_eq!(pptx::open(&t.s("a/kaputt.pptx")).unwrap_err(), "err.not_pptx");
}

/// Lage, Farben und Schriftformat kommen aus Layout, Master und Design.
#[test]
fn pptx_erbt_lage_und_format() {
    let t = Tmp::new();
    let ns = r#"xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships""#;
    let rels = |kind: &str, target: &str| format!(r#"<Relationships><Relationship Id="rId1" Type="x/{kind}" Target="{target}"/></Relationships>"#);
    let part = |root: &str, tree: &str, extra: &str| format!(r#"<p:{root} {ns}><p:cSld><p:spTree>{tree}</p:spTree></p:cSld>{extra}</p:{root}>"#);
    let xfrm = |x: u32| format!(r#"<a:xfrm><a:off x="{x}" y="20"/><a:ext cx="300" cy="40"/></a:xfrm>"#);
    let title = r#"<p:nvSpPr><p:nvPr><p:ph type="title"/></p:nvPr></p:nvSpPr>"#;
    let slide = part("sld", &format!(r#"<p:sp>{title}<p:spPr/><p:txBody><a:p><a:r><a:t>Titel</a:t></a:r></a:p></p:txBody></p:sp><p:grpSp><p:grpSpPr><a:xfrm><a:off x="100" y="100"/><a:ext cx="200" cy="200"/><a:chOff x="0" y="0"/><a:chExt cx="100" cy="100"/></a:xfrm></p:grpSpPr><p:sp><p:spPr><a:xfrm><a:off x="10" y="10"/><a:ext cx="50" cy="50"/></a:xfrm><a:solidFill><a:schemeClr val="accent1"><a:lumMod val="50000"/></a:schemeClr></a:solidFill></p:spPr><p:txBody><a:p/></p:txBody></p:sp></p:grpSp>"#), "");
    let layout = part("sldLayout", &format!(r#"<p:sp>{title}<p:spPr>{}</p:spPr></p:sp><p:sp><p:spPr>{}</p:spPr><p:txBody><a:p><a:r><a:t>Fest</a:t></a:r></a:p></p:txBody></p:sp>"#, xfrm(111), xfrm(5)), "");
    let master = part("sldMaster", &format!(r#"<p:sp>{title}<p:spPr>{}</p:spPr></p:sp>"#, xfrm(999)), r#"<p:clrMap bg1="lt1" tx1="dk1"/><p:txStyles><p:titleStyle><a:lvl1pPr algn="ctr"><a:defRPr sz="4400"><a:solidFill><a:schemeClr val="tx1"/></a:solidFill><a:latin typeface="+mj-lt"/></a:defRPr></a:lvl1pPr></p:titleStyle></p:txStyles>"#);
    let theme = format!(r#"<a:theme {ns}><a:themeElements><a:clrScheme><a:dk1><a:srgbClr val="102030"/></a:dk1><a:accent1><a:srgbClr val="FF0000"/></a:accent1></a:clrScheme><a:fontScheme><a:majorFont><a:latin typeface="Georgia"/></a:majorFont></a:fontScheme></a:themeElements></a:theme>"#);
    let presentation = format!(r#"<p:presentation {ns}><p:sldIdLst><p:sldId id="256" r:id="rId1"/></p:sldIdLst><p:sldSz cx="1000" cy="500"/></p:presentation>"#);
    docx_datei(
        &t.p("a/v.pptx"),
        &[
            ("ppt/presentation.xml", presentation.as_bytes()),
            ("ppt/_rels/presentation.xml.rels", rels("slide", "slides/slide1.xml").as_bytes()),
            ("ppt/slides/slide1.xml", slide.as_bytes()),
            ("ppt/slides/_rels/slide1.xml.rels", rels("slideLayout", "../slideLayouts/l.xml").as_bytes()),
            ("ppt/slideLayouts/l.xml", layout.as_bytes()),
            ("ppt/slideLayouts/_rels/l.xml.rels", rels("slideMaster", "../slideMasters/m.xml").as_bytes()),
            ("ppt/slideMasters/m.xml", master.as_bytes()),
            ("ppt/slideMasters/_rels/m.xml.rels", rels("theme", "../theme/t.xml").as_bytes()),
            ("ppt/theme/t.xml", theme.as_bytes()),
        ],
    );
    let opened = pptx::open(&t.s("a/v.pptx")).unwrap();
    assert_eq!((opened.width, opened.height), (1000.0, 500.0));
    let shapes = &opened.slides[0].shapes;
    // Zuerst die feste Form des Layouts, dann Titel und Gruppeninhalt der Folie.
    assert_eq!(shapes.iter().map(|s| s.fixed).collect::<Vec<_>>(), [true, false, false]);
    assert_eq!(shapes[1].frame.unwrap().x, 111.0);
    let para = &absaetze(&shapes[1])[0];
    assert_eq!(para.align, "ctr");
    let font = &para.runs[0].font;
    assert_eq!((font.size, font.color.as_deref(), font.family.as_deref()), (Some(44.0), Some("#102030"), Some("Georgia")));
    let frame = shapes[2].frame.unwrap();
    assert_eq!((frame.x, frame.y, frame.w, frame.h), (120.0, 120.0, 100.0, 100.0));
    assert!(matches!(&shapes[2].shape, pptx::Shape::Text { fill: Some(f), .. } if f == "#800000"));
}

/// Diagramme kommen aus den gespeicherten Werten, SmartArt aus der mitgespeicherten Zeichnung.
#[test]
fn pptx_liefert_diagramme_und_smartart() {
    let t = Tmp::new();
    let ns = r#"xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart" xmlns:dgm="http://schemas.openxmlformats.org/drawingml/2006/diagram" xmlns:dsp="http://schemas.microsoft.com/office/drawing/2008/diagram""#;
    let rels = |list: &[(&str, &str, &str)]| {
        let inner: String = list.iter().map(|(id, kind, target)| format!(r#"<Relationship Id="{id}" Type="x/{kind}" Target="{target}"/>"#)).collect();
        format!("<Relationships>{inner}</Relationships>")
    };
    let frame = |inner: &str| format!(r#"<p:graphicFrame><p:xfrm><a:off x="100" y="200"/><a:ext cx="300" cy="400"/></p:xfrm><a:graphic><a:graphicData>{inner}</a:graphicData></a:graphic></p:graphicFrame>"#);
    // Ein Diagramm, eine SmartArt-Grafik und ein Verweis ins Leere.
    let tree = [r#"<c:chart r:id="rId1"/>"#, r#"<dgm:relIds r:dm="rId2"/>"#, r#"<c:chart r:id="rId9"/>"#].map(frame).concat();
    let slide = format!(r#"<p:sld {ns}><p:cSld><p:spTree>{tree}</p:spTree></p:cSld></p:sld>"#);
    let points = |values: &[&str]| values.iter().enumerate().map(|(i, v)| format!(r#"<c:pt idx="{i}"><c:v>{v}</c:v></c:pt>"#)).collect::<String>();
    let chart = format!(
        r#"<c:chartSpace {ns}><c:chart><c:title><c:tx><c:rich><a:p><a:r><a:t>Umsatz</a:t></a:r></a:p></c:rich></c:tx></c:title><c:plotArea><c:barChart><c:barDir val="bar"/><c:grouping val="stacked"/><c:ser><c:tx><c:v>Nord</c:v></c:tx><c:spPr><a:solidFill><a:srgbClr val="112233"/></a:solidFill></c:spPr><c:cat><c:strRef><c:strCache>{}</c:strCache></c:strRef></c:cat><c:val><c:numRef><c:numCache>{}</c:numCache></c:numRef></c:val></c:ser></c:barChart></c:plotArea><c:legend/></c:chart></c:chartSpace>"#,
        points(&["Q1", "Q2"]),
        points(&["1.5", "x"]),
    );
    let data = format!(r#"<dgm:dataModel {ns}><dgm:extLst><a:ext><dsp:dataModelExt relId="rId3"/></a:ext></dgm:extLst></dgm:dataModel>"#);
    let drawing = format!(r#"<dsp:drawing {ns}><dsp:spTree><dsp:sp><dsp:spPr><a:xfrm><a:off x="10" y="20"/><a:ext cx="100" cy="50"/></a:xfrm></dsp:spPr><dsp:txBody><a:bodyPr lIns="0"/><a:p><a:r><a:t>Schritt</a:t></a:r></a:p></dsp:txBody><dsp:txXfrm><a:off x="15" y="20"/><a:ext cx="90" cy="50"/></dsp:txXfrm></dsp:sp></dsp:spTree></dsp:drawing>"#);
    let presentation = format!(r#"<p:presentation {ns}><p:sldIdLst><p:sldId id="256" r:id="rId1"/></p:sldIdLst></p:presentation>"#);
    docx_datei(
        &t.p("a/d.pptx"),
        &[
            ("ppt/presentation.xml", presentation.as_bytes()),
            ("ppt/_rels/presentation.xml.rels", rels(&[("rId1", "slide", "slides/slide1.xml")]).as_bytes()),
            ("ppt/slides/slide1.xml", slide.as_bytes()),
            ("ppt/slides/_rels/slide1.xml.rels", rels(&[("rId1", "chart", "../charts/chart1.xml"), ("rId2", "diagramData", "../diagrams/data1.xml"), ("rId3", "diagramDrawing", "../diagrams/drawing1.xml"), ("rId9", "chart", "../charts/fehlt.xml")]).as_bytes()),
            ("ppt/charts/chart1.xml", chart.as_bytes()),
            ("ppt/diagrams/data1.xml", data.as_bytes()),
            ("ppt/diagrams/drawing1.xml", drawing.as_bytes()),
        ],
    );
    let opened = pptx::open(&t.s("a/d.pptx")).unwrap();
    let shapes = &opened.slides[0].shapes;
    assert_eq!(shapes.len(), 3);
    let pptx::Shape::Chart(chart) = &shapes[0].shape else { panic!("{:?}", shapes[0]) };
    assert_eq!((chart.title.as_deref(), chart.legend, chart.horizontal, chart.grouping.as_str()), (Some("Umsatz"), true, true, "stacked"));
    assert_eq!(chart.categories, ["Q1", "Q2"]);
    let series = &chart.series[0];
    assert_eq!((series.kind, series.name.as_str(), series.color.as_str()), ("bar", "Nord", "#112233"));
    assert_eq!(series.values, [Some(1.5), None]);
    // Die Form der Zeichnung liegt im Rahmen der Grafik und ist nicht änderbar.
    let frame = shapes[1].frame.unwrap();
    assert!(shapes[1].fixed);
    assert_eq!((frame.x, frame.y, frame.w, frame.h), (110.0, 220.0, 100.0, 50.0));
    assert_eq!(absaetze(&shapes[1])[0].text, "Schritt");
    assert!(matches!(&shapes[1].shape, pptx::Shape::Text { inset, .. } if inset[0] == 5.0));
    assert!(matches!(shapes[2].shape, pptx::Shape::Missing));
}

// ---------- SQLite ----------

fn sql(db: &str, text: &str, write: bool) -> Result<sqlite::Answer, String> {
    sqlite::query(db, text, write, &AtomicBool::new(false))
}

/// Leere Datei als neue Datenbank mit einer Tabelle und einer Sicht.
fn database(tmp: &Tmp) -> String {
    let db = tmp.s("a/daten.db");
    fs::write(&db, "").unwrap();
    sql(&db, "CREATE TABLE person (id INTEGER PRIMARY KEY, name TEXT); INSERT INTO person (name) VALUES ('Ada'), (NULL); CREATE VIEW namen AS SELECT name FROM person;", true).unwrap();
    db
}

#[test]
fn sqlite_struktur_und_abfrage() {
    let tmp = Tmp::new();
    let db = database(&tmp);
    let tables = sqlite::schema(&db).unwrap();
    assert_eq!(tables.iter().map(|t| (t.name.as_str(), t.view)).collect::<Vec<_>>(), [("person", false), ("namen", true)]);
    assert!(tables[0].columns[0].key);
    assert_eq!(tables[0].columns[1].kind, "TEXT");
    let r = sql(&db, "SELECT 1; SELECT id, name, x'0102', 9223372036854775807 FROM person ORDER BY id; -- Ende", false).unwrap();
    assert_eq!(r.columns[..2], ["id", "name"]);
    assert_eq!(serde_json::to_string(&r.rows[0]).unwrap(), r#"[1,"Ada",{"blob":2},"9223372036854775807"]"#);
    assert!(r.rows[1][1].is_null());
    assert!(!r.wrote && !r.truncated);
}

#[test]
fn sqlite_aendert_nur_mit_erlaubnis() {
    let tmp = Tmp::new();
    let db = database(&tmp);
    let copy = tmp.s("b/kopie.db");
    for text in ["DELETE FROM person".to_owned(), "SELECT 1; DROP TABLE person".to_owned(), format!("VACUUM INTO '{copy}'")] {
        assert_eq!(sql(&db, &text, false).unwrap_err(), "err.sqlite_readonly", "{text}");
    }
    assert!(!tmp.p("b/kopie.db").exists());
    let r = sql(&db, "UPDATE person SET name = 'x'", true).unwrap();
    assert_eq!((r.changes, r.wrote), (2, true));
    assert_eq!(sql(&db, "BEGIN; DELETE FROM person", true).unwrap_err(), "err.sqlite_open_transaction");
    assert_eq!(sql(&db, "SELECT * FROM person", false).unwrap().rows.len(), 2);
}

#[test]
fn sqlite_grenzen_und_fehler() {
    let tmp = Tmp::new();
    let db = database(&tmp);
    let endless = "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n) SELECT i FROM n";
    let r = sql(&db, endless, false).unwrap();
    assert_eq!((r.rows.len(), r.truncated), (sqlite::MAX_ROWS, true));
    // Abbruch während einer laufenden Anweisung.
    let cancel = AtomicBool::new(false);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            std::thread::sleep(std::time::Duration::from_millis(200));
            cancel.store(true, Ordering::Relaxed);
        });
        let got = sqlite::query(&db, &format!("SELECT count(*) FROM ({endless})"), false, &cancel);
        assert_eq!(got.unwrap_err(), "err.sqlite_cancelled");
    });
    assert!(sql(&db, "SELEKT", false).unwrap_err().starts_with("err.sqlite\u{1f}"));
    fs::write(tmp.p("a/text.db"), "kein SQLite, nur Text").unwrap();
    assert_eq!(sqlite::schema(&tmp.s("a/text.db")).unwrap_err(), "err.not_sqlite");
    assert!(sqlite::schema(&tmp.s("a/fehlt.db")).is_err());
    assert!(!tmp.p("a/fehlt.db").exists());
}

#[test]
fn sqlite_liest_wal_datenbank() {
    let tmp = Tmp::new();
    let db = database(&tmp);
    sql(&db, "PRAGMA journal_mode=WAL", true).unwrap();
    assert_eq!(sqlite::schema(&db).unwrap().len(), 2);
    assert_eq!(sql(&db, "SELECT * FROM person", false).unwrap().rows.len(), 2);
}

#[test]
fn sqlite_csv_export_vollstaendig_und_ohne_ueberschreiben() {
    let tmp = Tmp::new();
    let db = database(&tmp);
    let cancel = AtomicBool::new(false);
    let export = |text: &str| sqlite::export_csv(&db, text, &cancel);
    let first = export("SELECT 1; SELECT 'a,b' AS \"x;y\", 'sag \"ja\"' AS q, NULL AS n, '' AS leer, 1.5 AS r, x'0AFF' AS b, 'Zeile\nzwei' AS z").unwrap();
    assert_eq!((first.name.as_str(), first.rows), ("daten.csv", 1));
    assert_eq!(tmp.read("a/daten.csv"), "\u{feff}\"x;y\",q,n,leer,r,b,z\r\n\"a,b\",\"sag \"\"ja\"\"\",,\"\",1.5,0AFF,\"Zeile\nzwei\"\r\n");
    // Mehr als die Anzeige zeigt, unter neuem Namen.
    let many = "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n LIMIT 2500) SELECT i FROM n";
    let second = export(many).unwrap();
    assert_eq!((second.name.as_str(), second.rows), ("daten (2).csv", 2500));
    assert!(tmp.read("a/daten (2).csv").ends_with("\r\n2500\r\n"));
    assert!(tmp.read("a/daten.csv").contains("a,b"));
}

#[test]
fn sqlite_csv_export_hinterlaesst_bei_fehlern_nichts() {
    let tmp = Tmp::new();
    let db = database(&tmp);
    let export = |text: &str, stop: bool| sqlite::export_csv(&db, text, &AtomicBool::new(stop)).unwrap_err();
    assert_eq!(export("SELECT * FROM person; DELETE FROM person", false), "err.sqlite_readonly");
    assert_eq!(export("-- nichts", false), "err.sqlite_no_result");
    assert_eq!(export("SELECT 1", true), "err.sqlite_cancelled");
    assert!(export("SELECT * FROM fehlt", false).starts_with("err.sqlite\u{1f}"));
    assert!(!tmp.p("a/daten.csv").exists());
    assert_eq!(sql(&db, "SELECT * FROM person", false).unwrap().rows.len(), 2);
}

/// Skript für alle Zeilen, mit der Anzeige so, wie die Oberfläche sie zurückschickt.
fn script(db: &str, text: &str, kind: sqlite::Script) -> Result<String, String> {
    let rows = sql(db, text, false).unwrap().rows;
    sqlite::script(db, text, kind, 0, &rows, &AtomicBool::new(false))
}

#[test]
fn sqlite_skripte_aus_dem_ergebnis() {
    use sqlite::Script::{Delete, Insert, Update};
    let tmp = Tmp::new();
    let db = database(&tmp);
    sql(&db, "CREATE TABLE \"a b\" (k INTEGER, l TEXT, v REAL, d BLOB, g AS (k + 1), PRIMARY KEY (k, l)); INSERT INTO \"a b\" VALUES (9223372036854775807, 'O''Neil', 1.0, x'00FF')", true).unwrap();
    let all = "SELECT *, 2 AS extra FROM \"a b\"";
    assert_eq!(script(&db, all, Insert).unwrap(), "INSERT INTO \"a b\" (\"k\", \"l\", \"v\", \"d\") VALUES (9223372036854775807, 'O''Neil', 1.0, X'00FF');\n");
    assert_eq!(script(&db, all, Update).unwrap(), "UPDATE \"a b\" SET \"v\" = 1.0, \"d\" = X'00FF' WHERE \"k\" = 9223372036854775807 AND \"l\" = 'O''Neil';\n");
    assert_eq!(script(&db, all, Delete).unwrap(), "DELETE FROM \"a b\" WHERE \"k\" = 9223372036854775807 AND \"l\" = 'O''Neil';\n");
    // Lange Texte kommen ungekürzt ins Skript, und es läuft.
    sql(&db, &format!("UPDATE person SET name = '{}' WHERE id = 1", "x".repeat(20_000)), true).unwrap();
    let inserts = script(&db, "SELECT * FROM person ORDER BY id", Insert).unwrap();
    assert!(inserts.contains(&"x".repeat(20_000)) && inserts.ends_with("VALUES (2, NULL);\n"));
    sql(&db, &script(&db, "SELECT * FROM person", Delete).unwrap(), true).unwrap();
    sql(&db, &inserts, true).unwrap();
    assert_eq!(sql(&db, "SELECT * FROM person", false).unwrap().rows.len(), 2);
    // Nur die gewählten Zeilen.
    let text = "SELECT id FROM person ORDER BY id";
    let second = sql(&db, text, false).unwrap().rows.split_off(1);
    assert_eq!(sqlite::script(&db, text, Delete, 1, &second, &AtomicBool::new(false)).unwrap(), "DELETE FROM \"person\" WHERE \"id\" = 2;\n");
}

#[test]
fn sqlite_skripte_lehnen_unklare_ergebnisse_ab() {
    use sqlite::Script::{Delete, Insert, Update};
    let tmp = Tmp::new();
    let db = database(&tmp);
    sql(&db, "CREATE TABLE ort (id INTEGER PRIMARY KEY, name TEXT); INSERT INTO ort VALUES (7, 'Kiel')", true).unwrap();
    let fails = |text: &str, kind| script(&db, text, kind).unwrap_err();
    assert_eq!(fails("SELECT 1", Insert), "err.sqlite_no_table");
    assert_eq!(fails("SELECT * FROM person, ort", Insert), "err.sqlite_no_table");
    assert_eq!(fails("SELECT name FROM namen", Delete), "err.sqlite_no_key\u{1f}person");
    assert_eq!(fails("SELECT id FROM person", Update), "err.sqlite_only_key");
    // UNION meldet nur die erste Tabelle; die Zeile aus der zweiten darf kein DELETE werden.
    assert_eq!(fails("SELECT * FROM person UNION ALL SELECT * FROM ort", Delete), "err.sqlite_not_in_table\u{1f}person");
    assert_eq!(fails("SELECT a.id, b.name FROM person a, person b WHERE a.id = 2 AND b.id = 1", Update), "err.sqlite_not_in_table\u{1f}person");
    assert_eq!(fails("SELECT * FROM person UNION ALL SELECT * FROM ort", Insert), "err.sqlite_not_in_table\u{1f}person");
    // Seit der Anzeige geändert.
    let text = "SELECT * FROM ort";
    let shown = sql(&db, text, false).unwrap().rows;
    sql(&db, "UPDATE ort SET name = 'Husum'", true).unwrap();
    assert_eq!(sqlite::script(&db, text, Delete, 0, &shown, &AtomicBool::new(false)).unwrap_err(), "err.sqlite_changed");
}

fn pg_target(port: u16) -> postgres::Target {
    postgres::Target { host: "127.0.0.1".into(), port, database: String::new(), user: "postgres".into(), password: "test".into(), tls: postgres::Tls::Prefer }
}

#[test]
fn postgres_unreachable_and_cancelled() {
    // Auf Port 1 lauscht niemand.
    let error = postgres::run(&pg_target(1), "SELECT 1", true, &AtomicBool::new(false)).unwrap_err();
    assert!(error.starts_with("err.pg\u{1f}"), "{error}");
    let error = postgres::run(&pg_target(1), "SELECT 1", true, &AtomicBool::new(true)).unwrap_err();
    assert_eq!(error, "err.pg_cancelled");
    let error = postgres::structure(&pg_target(1), &AtomicBool::new(false)).unwrap_err();
    assert!(error.starts_with("err.pg\u{1f}"), "{error}");
}

/// Braucht einen Server: HM_PG_PORT=<Port> mit Benutzer postgres und Passwort test auf 127.0.0.1.
#[test]
fn postgres_scripts() {
    let Ok(port) = std::env::var("HM_PG_PORT") else { return };
    let target = pg_target(port.parse().unwrap());
    let run = |sql: &str| postgres::run(&target, sql, true, &AtomicBool::new(false));

    let done = run("DROP TABLE IF EXISTS hm; CREATE TABLE hm (id int PRIMARY KEY, name text);\n\
        INSERT INTO hm VALUES (1, 'Ä'), (2, NULL); SELECT id, name FROM hm ORDER BY id;\n\
        SELECT id FROM hm WHERE false;").unwrap();
    assert_eq!(done.statements, 5);
    assert_eq!(done.sets[2].affected, 2);
    assert_eq!(done.sets[3].columns, ["id", "name"]);
    assert_eq!(done.sets[3].rows, [[Some("1".to_owned()), Some("Ä".to_owned())], [Some("2".to_owned()), None]]);
    assert_eq!((done.sets[4].columns.len(), done.sets[4].rows.len()), (1, 0));

    // Dollar-Anführung mit Semikolons bleibt eine Anweisung.
    assert_eq!(run("DO $$ BEGIN PERFORM 1; PERFORM 2; END $$;").unwrap().statements, 1);

    let many = run("SELECT generate_series(1, 1500)").unwrap();
    assert_eq!((many.sets[0].rows.len(), many.sets[0].truncated, many.sets[0].affected), (postgres::MAX_ROWS, true, 1500));
    let sets = run(&"SELECT 1;".repeat(120)).unwrap();
    assert_eq!((sets.statements, sets.sets.len()), (120, postgres::MAX_SETS));

    // Fehler nennt die Zeile, und nichts vom Skript bleibt bestehen.
    let error = run("DELETE FROM hm;\nSELECT 'ä';\nSELEC 1;").unwrap_err();
    assert!(error.starts_with("err.pg_line\u{1f}3\u{1f}"), "{error}");
    let error = run("DELETE FROM hm; SELECT 1/0").unwrap_err();
    assert!(error.contains("division by zero"), "{error}");
    assert_eq!(run("BEGIN; DELETE FROM hm;").unwrap_err(), "err.pg_open_transaction");
    assert_eq!(run("SELECT * FROM hm").unwrap().sets[0].affected, 2);
    run("BEGIN; DELETE FROM hm WHERE id = 2; COMMIT;").unwrap();
    assert_eq!(run("SELECT * FROM hm").unwrap().sets[0].affected, 1);

    assert_eq!(run("COPY hm TO STDOUT").unwrap_err(), "err.pg_copy");
    assert_eq!(run("COPY hm FROM STDIN").unwrap_err(), "err.pg_copy");

    // Abbrechen während der Abfrage
    let cancel = AtomicBool::new(false);
    let started = std::time::Instant::now();
    let error = std::thread::scope(|scope| {
        scope.spawn(|| {
            std::thread::sleep(std::time::Duration::from_millis(500));
            cancel.store(true, Ordering::Relaxed);
        });
        postgres::run(&target, "SELECT pg_sleep(30)", true, &cancel).unwrap_err()
    });
    assert_eq!(error, "err.pg_cancelled");
    assert!(started.elapsed().as_secs() < 10);

    // Struktur: Schlüssel (ohne INCLUDE-Spalten), Views, Partitionen und leere Tabellen
    run("DROP SCHEMA IF EXISTS hms CASCADE; CREATE SCHEMA hms;\n\
        CREATE TABLE hms.a (x int, y varchar(5) NOT NULL, z text, PRIMARY KEY (y, x) INCLUDE (z));\n\
        ALTER TABLE hms.a ADD weg int; ALTER TABLE hms.a DROP weg;\n\
        CREATE VIEW hms.b AS SELECT z FROM hms.a; CREATE TABLE hms.c ();\n\
        CREATE TABLE hms.p (id int) PARTITION BY RANGE (id);\n\
        CREATE TABLE hms.p1 PARTITION OF hms.p FOR VALUES FROM (0) TO (9);").unwrap();
    let all = postgres::structure(&target, &AtomicBool::new(false)).unwrap();
    assert!(all.iter().all(|t| t.schema != "pg_catalog" && t.schema != "information_schema"));
    let found: Vec<_> = all.iter().filter(|t| t.schema == "hms").collect();
    assert_eq!(found.iter().map(|t| (t.name.as_str(), t.view)).collect::<Vec<_>>(), [("a", false), ("b", true), ("c", false), ("p", false)]);
    let columns: Vec<_> = found[0].columns.iter().map(|c| (c.name.as_str(), c.kind.as_str(), c.key, c.not_null)).collect();
    assert_eq!(columns, [("x", "integer", true, true), ("y", "character varying(5)", true, true), ("z", "text", false, false)]);
    assert!(found[2].columns.is_empty());

    let wrong = postgres::Target { password: "falsch".into(), ..pg_target(target.port) };
    let error = postgres::run(&wrong, "SELECT 1", true, &AtomicBool::new(false)).unwrap_err();
    assert!(error.contains("password authentication failed"), "{error}");
    // Der Testserver hat kein TLS: Mit Zertifikatsprüfung darf nichts unverschlüsselt gesendet werden.
    let verify = postgres::Target { tls: postgres::Tls::Verify, ..pg_target(target.port) };
    assert!(postgres::run(&verify, "SELECT 1", true, &AtomicBool::new(false)).is_err());
}

/// Wie postgres_scripts: braucht HM_PG_PORT.
#[test]
fn postgres_read_only_scripts_and_export() {
    use sqlite::Script::{Delete, Insert, Update};
    let Ok(port) = std::env::var("HM_PG_PORT") else { return };
    let target = pg_target(port.parse().unwrap());
    let off = AtomicBool::new(false);
    let write = |sql: &str| postgres::run(&target, sql, true, &off).unwrap();
    let read = |sql: &str| postgres::run(&target, sql, false, &off);
    write("DROP SCHEMA IF EXISTS hmr CASCADE; CREATE SCHEMA hmr;\n\
        CREATE TABLE hmr.p (id int PRIMARY KEY, name text, ok boolean, twice int GENERATED ALWAYS AS (id * 2) STORED);\n\
        INSERT INTO hmr.p VALUES (1, 'O''Hara; x', true), (2, NULL, false); CREATE VIEW hmr.v AS SELECT name FROM hmr.p;");

    let done = read("-- a; b\n/* c; /* d */ */ SET search_path = hmr; SELECT ';' AS \"a;b\", E'\\';', $x$;$x$; (SELECT * FROM p) ;;").unwrap();
    assert_eq!((done.statements, done.wrote), (3, false));
    assert_eq!(done.sets[1].rows[0], [Some(";".to_owned()), Some("';".to_owned()), Some(";".to_owned())]);

    // Nichts davon darf etwas ändern, auch nicht über die Transaktion hinaus.
    for sql in [
        "DELETE FROM hmr.p",
        "WITH d AS (DELETE FROM hmr.p RETURNING *) SELECT * FROM d",
        "EXPLAIN ANALYZE DELETE FROM hmr.p",
        "COMMIT; DELETE FROM hmr.p",
        "SELECT 1; ROLLBACK; BEGIN READ WRITE; DELETE FROM hmr.p; COMMIT",
        "SET transaction_read_only = off; DELETE FROM hmr.p",
        "DROP TABLE hmr.p CASCADE",
        "CREATE FUNCTION hmr.f() RETURNS int LANGUAGE sql BEGIN ATOMIC SELECT 1; END",
    ] {
        let error = read(sql).unwrap_err();
        assert!(error == "err.pg_readonly" || error.contains("read-write mode"), "{sql}: {error}");
    }
    assert_eq!(read("SELECT * FROM hmr.p").unwrap().sets[0].affected, 2);
    // Fehler statt Rückfrage, mit der Zeile im Skript
    let error = read("SELECT 1;\nSELECT 2;\nSELEC 3").unwrap_err();
    assert!(error.starts_with("err.pg_line\u{1f}3\u{1f}"), "{error}");

    let script = |sql: &str, kind| {
        let rows = read(sql)?.sets.pop().unwrap().rows;
        let index = sql.matches(';').count();
        postgres::script(&target, sql, index, kind, 0, &rows, &off)
    };
    let all = "SELECT * FROM hmr.p ORDER BY id";
    assert_eq!(script(all, Insert).unwrap(), "INSERT INTO \"hmr\".\"p\" (\"id\", \"name\", \"ok\") VALUES (1, 'O''Hara; x', TRUE);\n\
        INSERT INTO \"hmr\".\"p\" (\"id\", \"name\", \"ok\") VALUES (2, NULL, FALSE);\n");
    assert!(script(all, Update).unwrap().starts_with("UPDATE \"hmr\".\"p\" SET \"name\" = 'O''Hara; x', \"ok\" = TRUE WHERE \"id\" = 1;\n"));
    let shown = read(all).unwrap().sets.pop().unwrap().rows;
    assert_eq!(postgres::script(&target, all, 0, Delete, 1, &shown[1..], &off).unwrap(), "DELETE FROM \"hmr\".\"p\" WHERE \"id\" = 2;\n");
    assert_eq!(script("SELECT 1", Insert).unwrap_err(), "err.sqlite_no_table");
    assert_eq!(script("SELECT name FROM hmr.p", Delete).unwrap_err(), "err.sqlite_no_key\u{1f}hmr.p");
    assert_eq!(script("SELECT id FROM hmr.p", Update).unwrap_err(), "err.sqlite_only_key");
    let mixed = "SELECT a.id, b.name FROM hmr.p a, hmr.p b WHERE a.id = 2 AND b.id = 1";
    assert_eq!(script(mixed, Update).unwrap_err(), "err.sqlite_not_in_table\u{1f}hmr.p");
    write("UPDATE hmr.p SET ok = true WHERE id = 2");
    assert_eq!(postgres::script(&target, all, 0, Delete, 0, &shown, &off).unwrap_err(), "err.sqlite_changed");

    let tmp = std::env::temp_dir().join(format!("hm-pg-{}", std::process::id()));
    std::fs::create_dir_all(&tmp).unwrap();
    let export = |sql: &str| postgres::export_csv(&target, sql, &tmp, &off);
    let first = export("SELECT 1; SELECT id, name, '' AS e FROM hmr.p ORDER BY id").unwrap();
    assert_eq!((first.name.as_str(), first.rows), ("postgres.csv", 2));
    assert_eq!(std::fs::read_to_string(tmp.join(&first.name)).unwrap(), "\u{feff}id,name,e\r\n1,\"O'Hara; x\",\"\"\r\n2,,\"\"\r\n");
    assert_ne!(export("SELECT 1").unwrap().name, first.name);
    assert_eq!(export("DELETE FROM hmr.p").unwrap_err(), "err.pg_readonly");
    assert_eq!(export("-- nichts").unwrap_err(), "err.sqlite_no_result");
    assert_eq!(std::fs::read_dir(&tmp).unwrap().count(), 2);
    std::fs::remove_dir_all(&tmp).unwrap();
}
