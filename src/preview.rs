//! Vorschau: Textdateien und Bilder lesen und speichern, Markdown in HTML wandeln.
use crate::{limit, msg};
use percent_encoding::percent_decode_str;
use pulldown_cmark::{html, CowStr, Event, Options, Parser, Tag};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

/// Größere Dateien würden den Editor im Fenster ausbremsen.
pub const MAX_TEXT: u64 = 20 * 1024 * 1024;
/// Grenze für bearbeitbare Bilder.
pub const MAX_IMAGE: u64 = 50 * 1024 * 1024;

#[derive(Debug, Serialize)]
pub struct Text {
    /// Zeilenenden immer als \n, so wie das Textfeld sie liefert.
    pub text: String,
    pub crlf: bool,
    pub mtime: f64,
}

#[derive(Debug, Serialize)]
pub struct Saved {
    pub mtime: f64,
    pub size: u64,
}

pub(crate) fn mtime(m: &fs::Metadata) -> f64 {
    m.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0.0, |d| d.as_secs_f64() * 1000.0)
}

pub fn read_text(path: &str) -> Result<Text, String> {
    let fail = |e: std::io::Error| msg("err.read_file", &[&e.to_string()]);
    let meta = fs::metadata(path).map_err(fail)?;
    if !meta.is_file() {
        return Err(msg("err.not_text", &[]));
    }
    if meta.len() > limit(MAX_TEXT) {
        // Große Binärdateien (Archive, Abbilder) gleich abweisen, statt erst nachzufragen.
        let mut head = Vec::new();
        fs::File::open(path).and_then(|f| f.take(8192).read_to_end(&mut head)).map_err(fail)?;
        if head.contains(&0) {
            return Err(msg("err.not_text", &[]));
        }
        return Err(msg("err.too_big", &[]));
    }
    let bytes = fs::read(path).map_err(fail)?;
    if bytes.contains(&0) {
        return Err(msg("err.not_text", &[]));
    }
    let text = String::from_utf8(bytes).map_err(|_| msg("err.not_text", &[]))?;
    let crlf = text.contains("\r\n");
    Ok(Text { text: text.replace("\r\n", "\n"), crlf, mtime: mtime(&meta) })
}

/// Speichert in eine vorhandene Datei. `expected` ist der Änderungszeitpunkt beim Lesen;
/// weicht er ab, wird nichts überschrieben. None überschreibt ohne Prüfung.
pub fn write_text(path: &str, text: &str, crlf: bool, expected: Option<f64>) -> Result<Saved, String> {
    let body = if crlf { text.replace('\n', "\r\n") } else { text.to_owned() };
    replace(path, body.as_bytes(), expected)
}

#[derive(Clone, Copy, PartialEq)]
enum Format {
    Png,
    Jpeg,
}

fn format_of_name(path: &Path) -> Option<Format> {
    match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
        "png" => Some(Format::Png),
        "jpg" | "jpeg" => Some(Format::Jpeg),
        _ => None,
    }
}

fn format_of_content(bytes: &[u8]) -> Option<Format> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some(Format::Png)
    } else if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        Some(Format::Jpeg)
    } else {
        None
    }
}

/// Ein animiertes PNG kündigt sich mit einem acTL-Block vor den Bilddaten an.
fn animated_png(bytes: &[u8]) -> bool {
    let mut at = 8;
    while let Some(head) = bytes.get(at..at + 8) {
        match &head[4..] {
            b"acTL" => return true,
            b"IDAT" => return false,
            _ => at += 12 + u32::from_be_bytes([head[0], head[1], head[2], head[3]]) as usize,
        }
    }
    false
}

/// Liefert den Änderungszeitpunkt (f64, Little Endian) und dahinter den Dateiinhalt.
pub fn read_image(path: &str) -> Result<Vec<u8>, String> {
    let fail = |e: std::io::Error| msg("err.read_file", &[&e.to_string()]);
    // Wie beim Speichern zählt die Endung der Zieldatei.
    let real = fs::canonicalize(path).map_err(fail)?;
    let meta = fs::metadata(&real).map_err(fail)?;
    let format = format_of_name(&real);
    if !meta.is_file() || format.is_none() {
        return Err(msg("err.not_image", &[]));
    }
    if meta.len() > limit(MAX_IMAGE) {
        return Err(msg("err.image_too_big", &[]));
    }
    let bytes = fs::read(&real).map_err(fail)?;
    if format_of_content(&bytes) != format || (format == Some(Format::Png) && animated_png(&bytes)) {
        return Err(msg("err.not_image", &[]));
    }
    let mut out = mtime(&meta).to_le_bytes().to_vec();
    out.extend_from_slice(&bytes);
    Ok(out)
}

#[derive(Deserialize)]
struct ImageTarget {
    path: String,
    expected: Option<f64>,
    #[serde(default)]
    force: bool,
}

/// Aufbau: Länge der Angaben (u32, Little Endian), Angaben als JSON, Bilddaten.
/// Gespeichert wird nur, wenn die Bilddaten zur Dateiendung passen.
pub fn write_image(request: &[u8]) -> Result<Saved, String> {
    let invalid = || msg("err.not_image", &[]);
    let (len, rest) = request.split_first_chunk::<4>().ok_or_else(invalid)?;
    let (head, bytes) = rest.split_at_checked(u32::from_le_bytes(*len) as usize).ok_or_else(invalid)?;
    let target: ImageTarget = serde_json::from_slice(head).map_err(|_| invalid())?;
    // Die Endung der Zieldatei zählt, nicht die einer Verknüpfung darauf.
    let real = fs::canonicalize(&target.path).map_err(|e| msg("err.write_file", &[&e.to_string()]))?;
    let format = format_of_name(&real);
    if format.is_none() || format_of_content(bytes) != format {
        return Err(invalid());
    }
    // Sonst ließe sich das Ergebnis nicht mehr öffnen.
    if bytes.len() as u64 > crate::forced(target.force, || limit(MAX_IMAGE)) {
        return Err(msg("err.image_too_big", &[]));
    }
    replace(&target.path, bytes, target.expected)
}

pub(crate) fn replace(path: &str, body: &[u8], expected: Option<f64>) -> Result<Saved, String> {
    let fail = |e: std::io::Error| msg("err.write_file", &[&e.to_string()]);
    // Verknüpfungen auflösen, damit die Zieldatei geändert und nicht die Verknüpfung ersetzt wird
    let target = fs::canonicalize(Path::new(path)).map_err(fail)?;
    let meta = fs::metadata(&target).map_err(fail)?;
    if !meta.is_file() || meta.permissions().readonly() {
        return Err(msg("err.read_only", &[]));
    }
    if expected.is_some_and(|t| (t - mtime(&meta)).abs() > 0.001) {
        return Err(msg("err.changed_on_disk", &[]));
    }
    let name = target.file_name().map(|n| n.to_string_lossy().chars().take(60).collect::<String>()).unwrap_or_default();
    let tmp = target.with_file_name(format!(".{name}.{}.teil", std::process::id()));
    // Erst kopieren (behält Rechte und Attribute), dann schreiben und ersetzen: Ein Fehler lässt das Original heil.
    let written = fs::copy(&target, &tmp).and_then(|_| fs::write(&tmp, body)).and_then(|()| fs::rename(&tmp, &target));
    if let Err(e) = written {
        let _ = fs::remove_file(&tmp);
        return Err(fail(e));
    }
    let meta = fs::metadata(&target).map_err(fail)?;
    Ok(Saved { mtime: mtime(&meta), size: meta.len() })
}

fn safe_url(url: CowStr<'_>) -> CowStr<'_> {
    let scheme = url.split(['/', '?', '#']).next().and_then(|head| head.split_once(':')).map(|(s, _)| s.to_ascii_lowercase());
    match scheme.as_deref() {
        None | Some("http" | "https" | "mailto") => url,
        _ => CowStr::Borrowed(""),
    }
}

/// Eingebettetes HTML erscheint als Text, damit eine Datei nichts in die Oberfläche einschleusen kann.
pub fn markdown(source: &str) -> String {
    let options = Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    let events = Parser::new_ext(source, options).map(|event| match event {
        Event::Html(x) | Event::InlineHtml(x) => Event::Text(x),
        Event::Start(Tag::Link { link_type, dest_url, title, id }) => Event::Start(Tag::Link { link_type, dest_url: safe_url(dest_url), title, id }),
        Event::Start(Tag::Image { link_type, dest_url, title, id }) => Event::Start(Tag::Image { link_type, dest_url: safe_url(dest_url), title, id }),
        other => other,
    });
    let mut out = String::new();
    html::push_html(&mut out, events);
    out
}

/// Die HTML-Seite, die der Rahmen der Vorschau unter preview:// abruft.
pub struct Page {
    pub folder: PathBuf,
    pub name: String,
    /// Stand aus dem Editor, auch ungespeichert.
    pub html: String,
}

/// Skripte laufen, aber ohne eigenen Ursprung: kein Zugriff auf die App und kein Auslesen der Dateien daneben.
pub const PAGE_CSP: &str = "sandbox allow-scripts allow-forms; default-src preview: http://preview.localhost https: http: data: blob: 'unsafe-inline' 'unsafe-eval'; form-action 'none'";

fn mime(path: &Path) -> &'static str {
    match path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase().as_str() {
        "html" | "htm" => "text/html",
        "css" => "text/css",
        "js" | "mjs" => "text/javascript",
        "json" => "application/json",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "ico" => "image/x-icon",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "wasm" => "application/wasm",
        "mp3" => "audio/mpeg",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        _ => "application/octet-stream",
    }
}

/// Typ und Inhalt zum Pfad einer Anfrage (noch prozentkodiert). Nichts außerhalb des Ordners der Seite.
pub fn page_file(page: &Page, request: &str) -> Option<(&'static str, Vec<u8>)> {
    let relative = percent_decode_str(request.trim_start_matches('/')).decode_utf8().ok()?;
    if relative == page.name.as_str() {
        return Some(("text/html; charset=utf-8", page.html.clone().into_bytes()));
    }
    // Aufgelöst, damit weder ".." noch Verknüpfungen aus dem Ordner führen.
    let file = fs::canonicalize(page.folder.join(relative.as_ref())).ok()?;
    if !file.starts_with(fs::canonicalize(&page.folder).ok()?) {
        return None;
    }
    Some((mime(&file), fs::read(&file).ok()?))
}
