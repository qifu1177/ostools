//! Ordner als Zip packen und Zip-Dateien entpacken.
//! Beides entsteht zuerst unter einem Zwischennamen: Abbruch oder Fehler hinterlassen am Ziel nichts Halbes,
//! und Vorhandenes wird nie überschrieben.
use crate::files::{base, explain, lstat, unique_path, Explain, Failure, Progress};
use crate::msg;
use chrono::{DateTime, Local, NaiveDateTime};
use serde::Serialize;
use std::collections::HashSet;
use std::fs::{self, File, Metadata};
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use zip::result::ZipError;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

#[derive(Debug, Default, Serialize)]
pub struct Archived {
    /// Namen der am Ziel neu angelegten Einträge
    pub names: Vec<String>,
    /// Ausgelassene Verknüpfungen und Sonderdateien
    pub skipped: u64,
    pub errors: Vec<Failure>,
    pub aborted: bool,
}

struct Job<'a> {
    cancel: &'a AtomicBool,
    on_progress: &'a dyn Fn(Progress),
    last: Option<Instant>,
    done: u64,
    total: u64,
    current: String,
    skipped: u64,
}

impl<'a> Job<'a> {
    fn new(on_progress: &'a dyn Fn(Progress), cancel: &'a AtomicBool) -> Self {
        Job { cancel, on_progress, last: None, done: 0, total: 0, current: String::new(), skipped: 0 }
    }

    fn check(&self) -> Result<(), String> {
        // Der Text erscheint nie: Die Aufrufer melden den Abbruch über `aborted`.
        if self.cancel.load(Ordering::Relaxed) { Err(String::new()) } else { Ok(()) }
    }

    fn copy(&mut self, from: &mut impl Read, to: &mut impl Write) -> Result<(), String> {
        let mut buf = vec![0u8; 256 * 1024];
        loop {
            self.check()?;
            let n = from.read(&mut buf).explained()?;
            if n == 0 {
                return Ok(());
            }
            to.write_all(&buf[..n]).explained()?;
            self.done += n as u64;
            if self.last.is_none_or(|t| t.elapsed() > Duration::from_millis(100)) {
                self.last = Some(Instant::now());
                (self.on_progress)(Progress { done: self.done, total: self.total, current: self.current.clone() });
            }
        }
    }
}

fn temp_path(dest: &Path) -> PathBuf {
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    dest.join(format!(".harbormaster-{}-{stamp:x}.teil", std::process::id()))
}

/// Der Name am Ziel; ist er belegt, mit angehängter Nummer.
fn free_path(dest: &Path, name: &str) -> Result<PathBuf, String> {
    let p = dest.join(name);
    match lstat(&p).explained()? {
        Some(_) => unique_path(&p).explained(),
        None => Ok(p),
    }
}

fn zip_error(e: ZipError) -> String {
    match e {
        ZipError::Io(e) => explain(&e),
        _ => msg("err.zip_bad", &[]),
    }
}

// ---------- Packen ----------

struct Item {
    path: PathBuf,
    name: String,
    meta: Metadata,
}

/// Sammelt, was ins Archiv kommt. Verknüpfungen innerhalb eines Ordners wird nicht gefolgt.
fn collect(job: &mut Job, path: PathBuf, name: String, meta: Metadata, out: &mut Vec<Item>) -> Result<(), String> {
    job.check()?;
    // Ein Backslash im Namen würde beim Entpacken als Ordnertrenner gelesen.
    if !(meta.is_dir() || meta.is_file()) || base(&path).contains('\\') {
        job.skipped += 1;
        return Ok(());
    }
    if meta.is_file() {
        job.total += meta.len();
        out.push(Item { path, name, meta });
        return Ok(());
    }
    let fail = |e: io::Error| msg("err.zip_read", &[&base(&path), &explain(&e)]);
    let mut kids: Vec<_> = fs::read_dir(&path).map_err(fail)?.collect::<io::Result<_>>().map_err(fail)?;
    kids.sort_by_key(fs::DirEntry::file_name);
    out.push(Item { path: path.clone(), name: name.clone(), meta });
    for kid in kids {
        let child = kid.path();
        let file = kid.file_name().into_string().map_err(|_| msg("err.zip_name", &[&base(&child)]))?;
        let meta = fs::symlink_metadata(&child).explained()?;
        collect(job, child, format!("{name}/{file}"), meta, out)?;
    }
    Ok(())
}

fn options(meta: &Metadata) -> SimpleFileOptions {
    let mut o = SimpleFileOptions::default()
        .compression_method(CompressionMethod::Deflated)
        .large_file(meta.len() >= u64::from(u32::MAX));
    if let Ok(t) = meta.modified() {
        // Zip speichert Ortszeit; Zeiten vor 1980 kann es nicht darstellen.
        if let Ok(t) = zip::DateTime::try_from(DateTime::<Local>::from(t).naive_local()) {
            o = o.last_modified_time(t);
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        o = o.unix_permissions(meta.permissions().mode() & 0o777);
    }
    o
}

fn write_zip(job: &mut Job, items: &[Item], tmp: &Path) -> Result<(), String> {
    let file = File::create_new(tmp).explained()?;
    let mut zip = ZipWriter::new(BufWriter::new(file));
    for item in items {
        job.check()?;
        job.current = base(&item.path);
        if item.meta.is_dir() {
            zip.add_directory(item.name.as_str(), options(&item.meta)).map_err(zip_error)?;
        } else {
            let fail = |e: io::Error| msg("err.zip_read", &[&base(&item.path), &explain(&e)]);
            let mut input = File::open(&item.path).map_err(fail)?;
            zip.start_file(item.name.as_str(), options(&item.meta)).map_err(zip_error)?;
            job.copy(&mut input, &mut zip)?;
        }
    }
    zip.finish().map_err(zip_error)?.flush().explained()
}

fn pack(job: &mut Job, sources: &[String], dest: &Path) -> Result<String, String> {
    let real_dest = fs::canonicalize(dest).explained()?;
    let mut items = Vec::new();
    for src in sources.iter().map(Path::new) {
        // Eine selbst ausgewählte Verknüpfung steht für ihr Ziel.
        let meta = fs::metadata(src).explained()?;
        if meta.is_dir() && real_dest.starts_with(fs::canonicalize(src).explained()?) {
            return Err(msg("err.into_itself", &[]));
        }
        let name = src.file_name().ok_or_else(|| msg("err.whole_drive", &[]))?;
        let name = name.to_str().ok_or_else(|| msg("err.zip_name", &[&base(src)]))?;
        collect(job, src.to_path_buf(), name.into(), meta, &mut items)?;
    }
    // Ein Eintrag gibt dem Archiv seinen Namen, mehrere der gemeinsame Ordner.
    let first = Path::new(sources.first().ok_or_else(|| msg("err.zip_empty", &[]))?);
    let stem = match sources.len() {
        1 if first.is_file() => first.file_stem().map(|s| s.to_string_lossy().into_owned()),
        1 => Some(base(first)),
        _ => first.parent().and_then(Path::file_name).map(|s| s.to_string_lossy().into_owned()),
    };
    let tmp = temp_path(dest);
    let result = write_zip(job, &items, &tmp).and_then(|()| {
        job.check()?;
        let target = free_path(dest, &format!("{}.zip", stem.as_deref().unwrap_or("Archiv")))?;
        fs::rename(&tmp, &target).explained()?;
        Ok(base(&target))
    });
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

/// Packt die Einträge in eine neue Zip-Datei im Ordner dest.
pub fn zip(sources: &[String], dest: &str, on_progress: &dyn Fn(Progress), cancel: &AtomicBool) -> Result<Archived, String> {
    let mut job = Job::new(on_progress, cancel);
    let mut out = Archived::default();
    match pack(&mut job, sources, Path::new(dest)) {
        Ok(name) => out.names.push(name),
        Err(_) if job.check().is_err() => out.aborted = true,
        Err(why) => return Err(why),
    }
    out.skipped = job.skipped;
    Ok(out)
}

// ---------- Entpacken ----------

struct Planned {
    index: usize,
    path: PathBuf,
    dir: bool,
}

/// Prüft alle Einträge, bevor etwas geschrieben wird.
fn plan(job: &mut Job, archive: &mut ZipArchive<BufReader<File>>) -> Result<Vec<Planned>, String> {
    let mut out = Vec::new();
    for index in 0..archive.len() {
        job.check()?;
        let entry = archive.by_index_raw(index).map_err(zip_error)?;
        // Pfade, die aus dem Zielordner hinausführen, verwerfen das ganze Archiv.
        let path = entry.enclosed_name().ok_or_else(|| msg("err.zip_unsafe", &[]))?;
        // Zusatzdaten des macOS-Finders
        if path.as_os_str().is_empty() || path.starts_with("__MACOSX") {
            continue;
        }
        if entry.encrypted() {
            return Err(msg("err.zip_encrypted", &[]));
        }
        // Verknüpfungen könnten nach außen zeigen.
        if entry.is_symlink() {
            job.skipped += 1;
            continue;
        }
        job.total += entry.size();
        out.push(Planned { index, path, dir: entry.is_dir() });
    }
    Ok(out)
}

/// Der einzige Ordner auf oberster Ebene, falls alles darin liegt.
fn single_root(entries: &[Planned]) -> Option<&std::ffi::OsStr> {
    let tops: HashSet<_> = entries.iter().map(|e| e.path.components().next().map(|c| c.as_os_str())).collect();
    let top = if tops.len() == 1 { tops.into_iter().next()?? } else { return None };
    entries.iter().all(|e| e.dir || e.path.components().count() > 1).then_some(top)
}

fn modified(t: Option<zip::DateTime>) -> Option<filetime::FileTime> {
    let local = NaiveDateTime::try_from(t?).ok()?.and_local_timezone(Local).earliest()?;
    Some(filetime::FileTime::from_system_time(local.into()))
}

fn write_tree(job: &mut Job, archive: &mut ZipArchive<BufReader<File>>, entries: &[Planned], root: &Path) -> Result<(), String> {
    let mut dirs = Vec::new();
    for item in entries {
        job.check()?;
        job.current = base(&item.path);
        let target = root.join(&item.path);
        let mut entry = archive.by_index(item.index).map_err(zip_error)?;
        let time = modified(entry.last_modified());
        if item.dir {
            fs::create_dir_all(&target).explained()?;
            dirs.push((target, time));
            continue;
        }
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).explained()?;
        }
        let mut output = File::create_new(&target).explained()?;
        job.copy(&mut entry, &mut output)?;
        #[cfg(unix)]
        if let Some(mode) = entry.unix_mode() {
            use std::os::unix::fs::PermissionsExt;
            // Ohne Sonderbits; der Besitzer darf immer lesen und schreiben.
            output.set_permissions(fs::Permissions::from_mode(mode & 0o777 | 0o600)).explained()?;
        }
        drop(output);
        if let Some(time) = time {
            let _ = filetime::set_file_mtime(&target, time);
        }
    }
    // Erst jetzt, weil jede neue Datei die Zeit ihres Ordners ändert.
    for (dir, time) in dirs.into_iter().rev() {
        if let Some(time) = time {
            let _ = filetime::set_file_mtime(dir, time);
        }
    }
    Ok(())
}

fn extract(job: &mut Job, src: &Path, dest: &Path) -> Result<String, String> {
    let file = File::open(src).explained()?;
    let mut archive = ZipArchive::new(BufReader::new(file)).map_err(zip_error)?;
    let total = job.total;
    let entries = plan(job, &mut archive)?;
    // Der Fortschritt zählt je Archiv neu.
    job.done = 0;
    job.total -= total;
    let tmp = temp_path(dest);
    fs::create_dir(&tmp).explained()?;
    let result = write_tree(job, &mut archive, &entries, &tmp).and_then(|()| {
        job.check()?;
        // Liegt alles in einem Ordner, wird er selbst abgelegt, sonst ein Ordner mit dem Namen des Archivs.
        let (from, name) = match single_root(&entries) {
            Some(top) => (tmp.join(top), top.to_string_lossy().into_owned()),
            None => (tmp.clone(), src.file_stem().map_or_else(|| base(src), |s| s.to_string_lossy().into_owned())),
        };
        let target = free_path(dest, &name)?;
        fs::rename(from, &target).explained()?;
        Ok(base(&target))
    });
    // Bei Erfolg höchstens noch eine leere Hülle
    let _ = fs::remove_dir_all(&tmp);
    result
}

/// Entpackt jede Zip-Datei in einen neuen Ordner unter dest.
pub fn unzip(sources: &[String], dest: &str, on_progress: &dyn Fn(Progress), cancel: &AtomicBool) -> Result<Archived, String> {
    let dest = Path::new(dest);
    fs::metadata(dest).explained()?;
    let mut job = Job::new(on_progress, cancel);
    let mut out = Archived::default();
    for src in sources.iter().map(Path::new) {
        match extract(&mut job, src, dest) {
            Ok(name) => out.names.push(name),
            Err(_) if job.check().is_err() => break,
            Err(why) => out.errors.push(Failure { name: base(src), why }),
        }
    }
    out.aborted = job.check().is_err();
    out.skipped = job.skipped;
    Ok(out)
}
