//! Vorschau: Textdateien lesen und speichern, Markdown in HTML wandeln.
use crate::msg;
use pulldown_cmark::{html, CowStr, Event, Options, Parser, Tag};
use serde::Serialize;
use std::fs;
use std::path::Path;
use std::time::UNIX_EPOCH;

/// Größere Dateien würden den Editor im Fenster ausbremsen.
pub const MAX_TEXT: u64 = 2 * 1024 * 1024;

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

fn mtime(m: &fs::Metadata) -> f64 {
    m.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0.0, |d| d.as_secs_f64() * 1000.0)
}

pub fn read_text(path: &str) -> Result<Text, String> {
    let fail = |e: std::io::Error| msg("err.read_file", &[&e.to_string()]);
    let meta = fs::metadata(path).map_err(fail)?;
    if !meta.is_file() {
        return Err(msg("err.not_text", &[]));
    }
    if meta.len() > MAX_TEXT {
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
    let body = if crlf { text.replace('\n', "\r\n") } else { text.to_owned() };
    let name = target.file_name().map(|n| n.to_string_lossy().chars().take(60).collect::<String>()).unwrap_or_default();
    let tmp = target.with_file_name(format!(".{name}.{}.teil", std::process::id()));
    // Erst kopieren (behält Rechte und Attribute), dann schreiben und ersetzen: Ein Fehler lässt das Original heil.
    let written = fs::copy(&target, &tmp).and_then(|_| fs::write(&tmp, &body)).and_then(|()| fs::rename(&tmp, &target));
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
