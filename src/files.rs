//! Ordner lesen, kopieren, verschieben.
use crate::msg;
use regex::{Regex, RegexBuilder};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::fs::{self, Metadata};
use std::io::{self, ErrorKind, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub(crate) fn explain(e: &io::Error) -> String {
    #[cfg(unix)]
    if e.raw_os_error() == Some(libc::EMFILE) {
        return "io.too_many_open".into();
    }
    #[cfg(windows)]
    if e.raw_os_error() == Some(32) {
        return "io.denied_or_busy".into();
    }
    match e.kind() {
        ErrorKind::NotFound => "io.not_found",
        ErrorKind::PermissionDenied => "io.denied",
        ErrorKind::ResourceBusy => "io.busy",
        ErrorKind::StorageFull => "io.full",
        ErrorKind::AlreadyExists => "io.exists",
        ErrorKind::NotADirectory => "io.not_dir",
        ErrorKind::ReadOnlyFilesystem => "io.read_only",
        ErrorKind::InvalidFilename => "io.name_long",
        ErrorKind::DirectoryNotEmpty => "io.not_empty",
        _ => return e.to_string(),
    }
    .into()
}

pub(crate) trait Explain<T> {
    fn explained(self) -> Result<T, String>;
}
impl<T> Explain<T> for io::Result<T> {
    fn explained(self) -> Result<T, String> {
        self.map_err(|e| explain(&e))
    }
}

fn show(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}
pub(crate) fn base(p: &Path) -> String {
    p.file_name().map_or_else(|| show(p), |n| n.to_string_lossy().into_owned())
}

/// Metadaten ohne Verknüpfungen zu folgen; None, wenn nichts da ist.
pub(crate) fn lstat(p: &Path) -> io::Result<Option<Metadata>> {
    match fs::symlink_metadata(p) {
        Ok(m) => Ok(Some(m)),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

#[cfg(unix)]
fn same_file(a: &Path, b: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    match (fs::symlink_metadata(a), fs::symlink_metadata(b)) {
        (Ok(x), Ok(y)) => x.ino() != 0 && x.ino() == y.ino() && x.dev() == y.dev(),
        _ => false,
    }
}
#[cfg(windows)]
fn same_file(a: &Path, b: &Path) -> bool {
    same_file::is_same_file(a, b).unwrap_or(false)
}

/// Liegen beide Pfade auf verschiedenen Laufwerken?
#[cfg(unix)]
fn other_device(meta: &Metadata, _src: &Path, dest: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    fs::metadata(dest).map_or(true, |d| d.dev() != meta.dev())
}
#[cfg(windows)]
fn other_device(_meta: &Metadata, src: &Path, dest: &Path) -> bool {
    let prefix = |p: &Path| fs::canonicalize(p).ok().and_then(|c| c.components().next().map(|x| x.as_os_str().to_ascii_lowercase()));
    src.parent().and_then(prefix) != prefix(dest)
}

#[derive(Debug, Serialize)]
pub struct Crumb {
    pub name: String,
    pub path: String,
}
#[derive(Debug, Serialize, Clone)]
pub struct Entry {
    pub name: String,
    pub path: String,
    pub dir: bool,
    pub link: bool,
    pub size: u64,
    pub mtime: f64,
    pub locked: bool,
    pub hidden: bool,
    /// Fundstelle der Suche im Inhalt.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub excerpt: Option<String>,
}
#[derive(Debug, Serialize)]
pub struct Listing {
    pub path: String,
    pub name: String,
    pub parent: Option<String>,
    pub crumbs: Vec<Crumb>,
    pub entries: Vec<Entry>,
    pub free: Option<u64>,
}
#[derive(Debug, Serialize)]
pub struct Place {
    pub name: String,
    pub path: String,
}

fn crumbs(p: &Path) -> Vec<Crumb> {
    let mut acc = PathBuf::new();
    let mut out: Vec<Crumb> = Vec::new();
    for c in p.components() {
        acc.push(c.as_os_str());
        match c {
            Component::Prefix(x) => out.push(Crumb { name: x.as_os_str().to_string_lossy().into_owned(), path: show(&acc) }),
            // Unter Windows gehört der Backslash zum Laufwerkseintrag davor.
            Component::RootDir => match out.last_mut() {
                Some(drive) => drive.path = show(&acc),
                None => out.push(Crumb { name: show(&acc), path: show(&acc) }),
            },
            _ => out.push(Crumb { name: c.as_os_str().to_string_lossy().into_owned(), path: show(&acc) }),
        }
    }
    out
}

pub fn normalize(input: &str) -> Result<PathBuf, String> {
    let mut s = input.trim();
    if let Some(inner) = s.strip_prefix('"').and_then(|x| x.strip_suffix('"')) {
        s = inner;
    }
    let mut p = PathBuf::from(s);
    if s == "~" || s.starts_with("~/") || s.starts_with("~\\") {
        if let Some(home) = std::env::home_dir() {
            p = home.join(s[1..].trim_start_matches(['/', '\\']));
        }
    }
    if cfg!(windows) && s.len() == 2 && s.ends_with(':') {
        p = PathBuf::from(format!("{s}\\"));
    }
    if !p.is_absolute() {
        return Err(msg("err.full_path", &[]));
    }
    // "." und ".." auflösen, ohne Verknüpfungen zu folgen
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            _ => out.push(c.as_os_str()),
        }
    }
    Ok(out)
}

fn millis(t: io::Result<SystemTime>) -> f64 {
    t.ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0.0, |d| d.as_secs_f64() * 1000.0)
}

fn entry(d: &fs::DirEntry, name: String) -> Entry {
    let full = d.path();
    let kind = d.file_type().ok();
    let link = kind.is_some_and(|k| k.is_symlink());
    let (dir, size, mtime, locked) = match fs::metadata(&full) {
        Ok(m) => (m.is_dir(), if m.is_dir() { 0 } else { m.len() }, millis(m.modified()), false),
        Err(_) => (kind.is_some_and(|k| k.is_dir()), 0, 0.0, true),
    };
    let hidden = d.file_name().to_string_lossy().starts_with('.');
    Entry { name, path: show(&full), dir, link, size, mtime, locked, hidden, excerpt: None }
}

/// Mehr Treffer zeigt die Oberfläche nicht an.
pub const SEARCH_LIMIT: usize = 1000;

#[derive(Debug, Serialize)]
pub struct Matches {
    pub entries: Vec<Entry>,
    pub truncated: bool,
}

/// So oft meldet die Suche höchstens neue Treffer.
const SEARCH_BATCH: Duration = Duration::from_millis(200);

/// Die seit der letzten Meldung gefundenen Treffer.
#[derive(Clone, Serialize)]
pub struct Found {
    pub entries: Vec<Entry>,
}

/// * steht für beliebig viele Zeichen, ? für genau eines. Das Muster gilt für den ganzen Namen.
fn wildcard(pattern: &[char], name: &[char]) -> bool {
    let (mut p, mut n) = (0, 0);
    // Stelle nach dem letzten * und wie weit es bisher reicht
    let mut star = None;
    while n < name.len() {
        if pattern.get(p) == Some(&'*') {
            p += 1;
            star = Some((p, n));
        } else if pattern.get(p).is_some_and(|&c| c == '?' || c == name[n]) {
            p += 1;
            n += 1;
        } else if let Some((after, end)) = star {
            p = after;
            n = end + 1;
            star = Some((after, n));
        } else {
            return false;
        }
    }
    pattern[p..].iter().all(|&c| c == '*')
}

/// Größere Dateien übergeht die Suche im Inhalt.
pub const SEARCH_MAX_FILE: u64 = 10 * 1024 * 1024;

/// Die erste passende Zeile als „Nummer: Text“. None, wenn nichts passt oder die Datei nicht durchsucht wird.
fn find_in_file(path: &Path, needle: &Regex) -> Option<String> {
    let meta = fs::metadata(path).ok()?;
    // Nur gewöhnliche Dateien: Das Lesen aus einer Pipe würde hängen bleiben.
    if !meta.is_file() || meta.len() > SEARCH_MAX_FILE {
        return None;
    }
    let bytes = fs::read(path).ok()?;
    // Ein Nullbyte verrät eine Binärdatei.
    if bytes.contains(&0) {
        return None;
    }
    let text = String::from_utf8_lossy(&bytes);
    let (line, number, at) = text.trim_start_matches('\u{feff}').lines().zip(1..).find_map(|(l, n): (&str, usize)| needle.find(l).map(|m| (l, n, m.start())))?;
    // Etwas Text vor dem Treffer, damit man ihn einordnen kann
    let from = line[..at].char_indices().rev().nth(29).map_or(0, |(i, _)| i);
    let part: String = line[from..].chars().take(120).collect();
    Some(format!("{number}: {}{}", if from > 0 { "…" } else { "" }, part.trim()))
}

/// Sucht Dateien und Ordner, deren Name query enthält (ohne Groß-/Kleinschreibung), samt Unterordnern.
/// Mit * oder ? ist query ein Muster für den ganzen Namen. Mit regex ist query ein regulärer Ausdruck.
/// Mit content zählt statt des Namens der Text der Dateien, Zeile für Zeile; * und ? sind dann gewöhnliche Zeichen.
/// Der Name eines Treffers ist sein Pfad ab dem Startordner. Verknüpften Ordnern wird nicht gefolgt.
/// on_hits bekommt Treffer schon während der Suche; das Ergebnis enthält trotzdem alle.
pub fn search(input: &str, query: &str, regex: bool, content: bool, hidden: bool, on_hits: &dyn Fn(Found), cancel: &AtomicBool) -> Result<Matches, String> {
    let root = normalize(input)?;
    let fail = |e: io::Error| msg("err.open_dir", &[&root.display().to_string(), &explain(&e)]);
    let query = query.trim();
    let source = match (regex, content) {
        (true, _) => Some(query.to_owned()),
        (false, true) => Some(regex::escape(query)),
        (false, false) => None,
    };
    let regex = match source {
        Some(s) => Some(RegexBuilder::new(&s).case_insensitive(true).build().map_err(|_| msg("err.regex", &[]))?),
        None => None,
    };
    let needle = query.to_lowercase();
    let pattern: Option<Vec<char>> = needle.contains(['*', '?']).then(|| needle.chars().collect());
    let mut out = Matches { entries: Vec::new(), truncated: false };
    if needle.is_empty() {
        return Ok(out);
    }
    // Wie viele Treffer schon gemeldet sind und wann zuletzt; der erste wird sofort gemeldet.
    let (mut sent, mut last) = (0, None::<Instant>);
    // Ebene für Ebene, damit nahe Treffer auch beim Erreichen der Grenze dabei sind
    let mut queue = VecDeque::from([root.clone()]);
    let mut first = Some(fs::read_dir(&root).map_err(fail)?);
    while let Some(dir) = queue.pop_front() {
        // Unlesbare Unterordner werden übergangen.
        let Some(kids) = first.take().or_else(|| fs::read_dir(&dir).ok()) else { continue };
        for d in kids.flatten() {
            if cancel.load(Ordering::Relaxed) {
                return Ok(out);
            }
            if out.entries.len() > sent && last.map_or(true, |t| t.elapsed() >= SEARCH_BATCH) {
                on_hits(Found { entries: out.entries[sent..].to_vec() });
                (sent, last) = (out.entries.len(), Some(Instant::now()));
            }
            let name = d.file_name().to_string_lossy().into_owned();
            if !hidden && name.starts_with('.') {
                continue;
            }
            let lower = name.to_lowercase();
            let excerpt = match &regex {
                Some(r) if content => find_in_file(&d.path(), r),
                _ => None,
            };
            let hit = match (&regex, &pattern) {
                _ if content => excerpt.is_some(),
                (Some(r), _) => r.is_match(&name),
                (None, Some(p)) => wildcard(p, &lower.chars().collect::<Vec<_>>()),
                (None, None) => lower.contains(&needle),
            };
            if hit {
                if out.entries.len() == SEARCH_LIMIT {
                    out.truncated = true;
                    return Ok(out);
                }
                let full = d.path();
                let found = entry(&d, show(full.strip_prefix(&root).unwrap_or(&full)));
                out.entries.push(Entry { excerpt, ..found });
            }
            if d.file_type().is_ok_and(|t| t.is_dir()) {
                queue.push_back(d.path());
            }
        }
    }
    Ok(out)
}

pub fn list(input: &str) -> Result<Listing, String> {
    let dir = normalize(input)?;
    let fail = |e: io::Error| msg("err.open_dir", &[&dir.display().to_string(), &explain(&e)]);
    let mut entries = Vec::new();
    for d in fs::read_dir(&dir).map_err(fail)? {
        let d = d.map_err(fail)?;
        entries.push(entry(&d, d.file_name().to_string_lossy().into_owned()));
    }
    Ok(Listing {
        path: show(&dir),
        name: base(&dir),
        parent: dir.parent().map(show),
        crumbs: crumbs(&dir),
        entries,
        free: fs4::available_space(&dir).ok(),
    })
}

#[cfg(windows)]
pub fn drives() -> Vec<Place> {
    // Nicht erreichbare Netzlaufwerke dürfen die Liste nicht aufhalten.
    let checks: Vec<_> = ('A'..='Z')
        .map(|l| {
            let path = format!("{l}:\\");
            let (tx, rx) = std::sync::mpsc::channel();
            let probe = path.clone();
            std::thread::spawn(move || tx.send(Path::new(&probe).exists()));
            (path, rx)
        })
        .collect();
    let end = Instant::now() + Duration::from_millis(1500);
    checks
        .into_iter()
        .filter(|(_, rx)| rx.recv_timeout(end.saturating_duration_since(Instant::now())) == Ok(true))
        .map(|(path, _)| Place { name: path.clone(), path })
        .collect()
}

#[cfg(unix)]
pub fn drives() -> Vec<Place> {
    let mut out = vec![Place { name: "place.computer".into(), path: "/".into() }];
    let user = format!("/media/{}", std::env::var("USER").unwrap_or_default());
    for root in ["/Volumes", "/media", user.as_str(), "/mnt"] {
        let Ok(kids) = fs::read_dir(root) else { continue };
        for k in kids.flatten() {
            if k.file_type().is_ok_and(|t| t.is_dir()) {
                out.push(Place { name: k.file_name().to_string_lossy().into_owned(), path: show(&k.path()) });
            }
        }
    }
    out
}

fn check_name(name: &str) -> Result<&str, String> {
    let n = name.trim();
    if n.is_empty() || n == "." || n == ".." {
        return Err(msg("err.name_empty", &[]));
    }
    if n.contains(['/', '\0']) || (cfg!(windows) && n.contains(['\\', ':', '*', '?', '"', '<', '>', '|'])) {
        return Err(msg("err.name_chars", &[]));
    }
    Ok(n)
}

/// Pfade, die in ein anderes Programm gezogen werden dürfen: vollständig und vorhanden.
pub fn drag_paths(paths: &[String]) -> Result<Vec<PathBuf>, String> {
    if paths.is_empty() {
        return Err(msg("err.full_path", &[]));
    }
    paths
        .iter()
        .map(|p| {
            let path = PathBuf::from(p);
            if !path.is_absolute() {
                return Err(msg("err.full_path", &[]));
            }
            fs::symlink_metadata(&path).map_err(|e| msg("err.open_dir", &[p, &explain(&e)]))?;
            Ok(path)
        })
        .collect()
}

pub fn mkdir(dir: &str, name: &str) -> Result<String, String> {
    let n = check_name(name)?;
    fs::create_dir(Path::new(dir).join(n)).map_err(|e| msg("err.mkdir", &[name, &explain(&e)]))?;
    Ok(n.into())
}

/// Legt eine leere Datei an; Vorhandenes bleibt unangetastet.
pub fn mkfile(dir: &str, name: &str) -> Result<String, String> {
    let n = check_name(name)?;
    fs::File::create_new(Path::new(dir).join(n)).map_err(|e| msg("err.mkfile", &[name, &explain(&e)]))?;
    Ok(n.into())
}

pub fn rename(src: &str, name: &str) -> Result<String, String> {
    let n = check_name(name)?;
    let src = Path::new(src);
    let dst = src.parent().ok_or_else(|| msg("err.rename_entry", &[]))?.join(n);
    if dst.as_os_str() == src.as_os_str() {
        return Ok(n.into());
    }
    if lstat(&dst).explained()?.is_some() {
        // Reine Änderung der Groß-/Kleinschreibung: Ziel ist dieselbe Datei
        if !(same_file(src, &dst) && base(src).to_lowercase() == n.to_lowercase()) {
            return Err(msg("err.exists_here", &[n]));
        }
    }
    fs::rename(src, &dst).map_err(|e| msg("err.rename", &[&base(src), &explain(&e)]))?;
    Ok(n.into())
}

pub(crate) fn unique_path(p: &Path) -> io::Result<PathBuf> {
    let part = |s: Option<&std::ffi::OsStr>| s.map(|x| x.to_string_lossy().into_owned());
    let is_dir = fs::metadata(p).is_ok_and(|m| m.is_dir());
    let (stem, tail) = match part(p.extension()) {
        Some(ext) if !is_dir => (part(p.file_stem()).unwrap_or_default(), format!(".{ext}")),
        _ => (base(p), String::new()),
    };
    let mut i = 2;
    loop {
        let c = p.with_file_name(format!("{stem} ({i}){tail}"));
        if lstat(&c)?.is_none() {
            return Ok(c);
        }
        i += 1;
    }
}

fn parent_is(p: &Path, real: &Path) -> io::Result<bool> {
    match p.parent() {
        Some(d) => Ok(fs::canonicalize(d)? == real),
        None => Ok(false),
    }
}

#[derive(Debug, PartialEq, Serialize)]
pub struct Clash {
    pub name: String,
    pub dir: bool,
}

pub fn conflicts(sources: &[String], dest: &str) -> Result<Vec<Clash>, String> {
    let real = fs::canonicalize(dest).explained()?;
    let mut out = Vec::new();
    for s in sources.iter().map(Path::new) {
        if parent_is(s, &real).explained()? {
            continue; // gleicher Ordner, wird gesondert behandelt
        }
        if lstat(&Path::new(dest).join(base(s))).explained()?.is_some() {
            out.push(Clash { name: base(s), dir: fs::symlink_metadata(s).explained()?.is_dir() });
        }
    }
    Ok(out)
}

fn measure(p: &Path, cancel: &AtomicBool) -> u64 {
    if cancel.load(Ordering::Relaxed) {
        return 0;
    }
    match fs::symlink_metadata(p) {
        Ok(m) if m.is_dir() => fs::read_dir(p).map_or(0, |d| d.flatten().map(|e| measure(&e.path(), cancel)).sum()),
        Ok(m) if m.is_file() => m.len(),
        _ => 0,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    Copy,
    Move,
}
#[derive(Debug, Clone, Copy, Default, PartialEq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Conflict {
    Overwrite,
    #[default]
    Skip,
    Rename,
}
#[derive(Debug, Deserialize)]
pub struct TransferRequest {
    pub sources: Vec<String>,
    pub dest: String,
    pub mode: Mode,
    #[serde(default)]
    pub conflict: Conflict,
}
#[derive(Debug, Clone, Serialize)]
pub struct Progress {
    pub done: u64,
    pub total: u64,
    pub current: String,
}
#[derive(Debug, Serialize)]
pub struct Failure {
    pub name: String,
    pub why: String,
}
#[derive(Debug, Default, Serialize)]
pub struct TransferResult {
    pub files: u64,
    pub skipped: u64,
    pub errors: Vec<Failure>,
    pub aborted: bool,
}

struct Job<'a> {
    mode: Mode,
    conflict: Conflict,
    cancel: &'a AtomicBool,
    on_progress: &'a dyn Fn(Progress),
    last: Option<Instant>,
    done: u64,
    total: u64,
    current: String,
    result: TransferResult,
}

impl Job<'_> {
    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }
    fn report(&mut self, force: bool) {
        if force || self.last.is_none_or(|t| t.elapsed() > Duration::from_millis(100)) {
            self.last = Some(Instant::now());
            (self.on_progress)(Progress { done: self.done, total: self.total, current: self.current.clone() });
        }
    }
    fn fail(&mut self, p: &Path, why: String) {
        if !self.cancelled() {
            self.result.errors.push(Failure { name: base(p), why });
        }
    }

    fn copy_bytes(&mut self, src: &Path, tmp: &Path, s: &Metadata, counted: &mut u64) -> io::Result<()> {
        if s.len() <= 16 * 1024 * 1024 {
            fs::copy(src, tmp)?; // nutzt unter APFS und Btrfs das Klonen
            *counted = s.len();
            self.done += s.len();
            self.report(false);
            return Ok(());
        }
        let mut input = fs::File::open(src)?;
        let mut output = fs::OpenOptions::new().write(true).create_new(true).open(tmp)?;
        let mut buf = vec![0u8; 1024 * 1024];
        loop {
            if self.cancelled() {
                return Err(io::Error::other("abgebrochen"));
            }
            let n = input.read(&mut buf)?;
            if n == 0 {
                break;
            }
            output.write_all(&buf[..n])?;
            *counted += n as u64;
            self.done += n as u64;
            self.report(false);
        }
        output.set_permissions(s.permissions())
    }

    fn copy_file(&mut self, src: &Path, dst: &Path, s: &Metadata) -> io::Result<()> {
        // Erst in eine Zwischendatei schreiben: Ein Abbruch beschädigt so keine vorhandene Datei.
        let name = base(dst);
        let mut cut = name.len().min(180);
        while !name.is_char_boundary(cut) {
            cut -= 1;
        }
        let stamp = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        let tmp = dst.with_file_name(format!(".{}.{}-{stamp:x}.teil", &name[..cut], std::process::id()));
        let mut counted = 0;
        let copied = self.copy_bytes(src, &tmp, s, &mut counted).and_then(|()| {
            let times = (filetime::FileTime::from_last_access_time(s), filetime::FileTime::from_last_modification_time(s));
            let _ = filetime::set_file_times(&tmp, times.0, times.1);
            if self.cancelled() {
                return Err(io::Error::other("abgebrochen"));
            }
            fs::rename(&tmp, dst)
        });
        if copied.is_err() {
            self.done -= counted;
            let _ = fs::remove_file(&tmp);
        }
        copied
    }

    /// Liefert true, wenn src vollständig am Ziel angekommen ist.
    fn step(&mut self, src: &Path, dst: &Path) -> bool {
        if self.cancelled() {
            return false;
        }
        self.current = base(src);
        self.report(false);
        self.try_step(src, dst).unwrap_or_else(|why| {
            self.fail(src, why);
            false
        })
    }

    fn try_step(&mut self, src: &Path, dst: &Path) -> Result<bool, String> {
        let s = fs::symlink_metadata(src).explained()?;
        let t = lstat(dst).explained()?;
        let t_dir = t.as_ref().is_some_and(|t| t.is_dir() || (t.is_symlink() && fs::metadata(dst).is_ok_and(|m| m.is_dir())));
        if t.is_some() {
            if same_file(src, dst) {
                return Err(msg("err.same_file", &[]));
            }
            if !(s.is_dir() && t_dir) {
                if s.is_dir() != t_dir {
                    return Err(msg("err.other_kind", &[]));
                }
                if self.conflict != Conflict::Overwrite {
                    self.result.skipped += 1;
                    if s.is_file() {
                        self.done += s.len();
                    }
                    return Ok(false);
                }
            }
        }
        if self.mode == Mode::Move && (t.is_none() || !s.is_dir()) {
            match fs::rename(src, dst) {
                Ok(()) => {
                    self.result.files += 1;
                    return Ok(true);
                }
                Err(e) if e.kind() == ErrorKind::CrossesDevices => {}
                Err(e) => return Err(explain(&e)),
            }
        }
        if s.is_dir() {
            if t.is_none() {
                fs::create_dir(dst).explained()?;
            }
            let mut all = true;
            for kid in fs::read_dir(src).explained()? {
                let name = kid.explained()?.file_name();
                if !self.step(&src.join(&name), &dst.join(&name)) {
                    all = false;
                }
            }
            if self.cancelled() {
                return Ok(false);
            }
            if t.is_none() {
                let mtime = filetime::FileTime::from_last_modification_time(&s);
                let _ = filetime::set_file_mtime(dst, mtime);
                let _ = fs::set_permissions(dst, s.permissions());
            }
            if all && self.mode == Mode::Move {
                fs::remove_dir(src).explained()?;
            }
            return Ok(all);
        }
        if s.is_symlink() {
            let link = fs::read_link(src).explained()?;
            if t.is_some() {
                fs::remove_file(dst).explained()?;
            }
            symlink(&link, src, dst).explained()?;
        } else if s.is_file() {
            self.copy_file(src, dst, &s).explained()?;
        } else {
            return Err(msg("err.file_type", &[]));
        }
        if self.mode == Mode::Move {
            fs::remove_file(src).explained()?;
        }
        self.result.files += 1;
        Ok(true)
    }

    /// Prüft eine Quelle und bestimmt ihr Ziel; None bedeutet: nichts zu tun.
    fn plan(&mut self, src: &Path, dest: &Path, real_dest: &Path) -> Result<Option<PathBuf>, String> {
        let s = fs::symlink_metadata(src).explained()?;
        if s.is_dir() && real_dest.starts_with(fs::canonicalize(src).explained()?) {
            return Err(msg("err.into_itself", &[]));
        }
        let name = src.file_name().ok_or_else(|| msg("err.whole_drive", &[]))?;
        let mut dst = dest.join(name);
        if parent_is(src, real_dest).explained()? {
            if self.mode == Mode::Move {
                self.result.skipped += 1;
                return Ok(None);
            }
            dst = unique_path(&dst).explained()?;
        } else if self.conflict == Conflict::Rename && lstat(&dst).explained()?.is_some() {
            dst = unique_path(&dst).explained()?;
        }
        if self.mode == Mode::Copy || other_device(&s, src, real_dest) {
            self.total += measure(src, self.cancel);
        }
        Ok(Some(dst))
    }
}

#[cfg(unix)]
fn symlink(link: &Path, _src: &Path, dst: &Path) -> io::Result<()> {
    std::os::unix::fs::symlink(link, dst)
}
#[cfg(windows)]
fn symlink(link: &Path, src: &Path, dst: &Path) -> io::Result<()> {
    if fs::metadata(src).is_ok_and(|m| m.is_dir()) {
        std::os::windows::fs::symlink_dir(link, dst)
    } else {
        std::os::windows::fs::symlink_file(link, dst)
    }
}

/// Kopiert oder verschiebt Einträge nach dest. Ordner gleichen Namens werden zusammengeführt.
/// Beim Verschieben wird eine Quelle erst gelöscht, wenn sie vollständig am Ziel liegt.
pub fn transfer(req: &TransferRequest, on_progress: &dyn Fn(Progress), cancel: &AtomicBool) -> Result<TransferResult, String> {
    let dest = Path::new(&req.dest);
    let real_dest = fs::canonicalize(dest).explained()?;
    let mut job = Job {
        mode: req.mode,
        conflict: req.conflict,
        cancel,
        on_progress,
        last: None,
        done: 0,
        total: 0,
        current: String::new(),
        result: TransferResult::default(),
    };
    let mut planned = Vec::new();
    for src in req.sources.iter().map(PathBuf::from) {
        match job.plan(&src, dest, &real_dest) {
            Ok(Some(dst)) => planned.push((src, dst)),
            Ok(None) => {}
            Err(why) => job.fail(&src, why),
        }
    }
    for (src, dst) in planned {
        job.step(&src, &dst);
    }
    job.report(true);
    job.result.aborted = job.cancelled();
    Ok(job.result)
}
