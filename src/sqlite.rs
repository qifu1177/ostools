//! Vorschau: SQLite-Datenbanken ansehen und SQL ausführen.
use crate::files::unique_path;
use crate::msg;
use rusqlite::types::ValueRef;
use rusqlite::{fallible_iterator::FallibleIterator, Batch, Connection, OpenFlags};
use serde::Serialize;
use serde_json::{json, Value};
use std::fs::File;
use std::io::{self, BufWriter, Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// Mehr Zeilen würden die Oberfläche ausbremsen.
pub const MAX_ROWS: usize = 1000;
/// Längere Texte werden in der Anzeige gekürzt.
const MAX_CELL: usize = 10_000;
/// Obergrenze für den Text eines Ergebnisses insgesamt.
const MAX_RESULT: usize = 5 * 1024 * 1024;
/// Und für die Zahl seiner Felder, damit breite Tabellen die Oberfläche nicht ausbremsen.
const MAX_CELLS: usize = 50_000;
/// Größte Ganzzahl, die JavaScript genau darstellt.
const SAFE_INT: u64 = 1 << 53;

#[derive(Debug, Serialize)]
pub struct Table {
    pub name: String,
    pub view: bool,
    pub columns: Vec<Column>,
}

#[derive(Debug, Serialize)]
pub struct Column {
    pub name: String,
    pub kind: String,
    pub key: bool,
}

#[derive(Debug, Default, Serialize)]
pub struct Answer {
    /// Ergebnis der letzten Anweisung, die Spalten liefert; sonst leer.
    pub columns: Vec<String>,
    /// null, Zahl, Text oder {"blob": Länge}.
    pub rows: Vec<Vec<Value>>,
    pub truncated: bool,
    /// Geänderte Zeilen aller Anweisungen.
    pub changes: u64,
    /// Die Datenbank wurde verändert (auch Struktur).
    pub wrote: bool,
}

fn fail(e: rusqlite::Error) -> String {
    msg("err.sqlite", &[&e.to_string()])
}

fn connect(path: &str, write: bool) -> Result<Connection, String> {
    let read = |e: std::io::Error| msg("err.read_file", &[&e.to_string()]);
    if !std::fs::metadata(path).map_err(read)?.is_file() {
        return Err(msg("err.not_sqlite", &[]));
    }
    let mut head = Vec::new();
    std::fs::File::open(path).and_then(|f| f.take(16).read_to_end(&mut head)).map_err(read)?;
    // Eine leere Datei ist eine leere Datenbank.
    if !head.is_empty() && head != b"SQLite format 3\0" {
        return Err(msg("err.not_sqlite", &[]));
    }
    // Ohne CREATE und URI: Es wird genau die vorhandene Datei geöffnet.
    let mode = if write { OpenFlags::SQLITE_OPEN_READ_WRITE } else { OpenFlags::SQLITE_OPEN_READ_ONLY };
    let db = Connection::open_with_flags(path, mode | OpenFlags::SQLITE_OPEN_NO_MUTEX).map_err(fail)?;
    db.busy_timeout(Duration::from_secs(2)).map_err(fail)?;
    Ok(db)
}

/// Tabellen und Sichten mit ihren Spalten.
pub fn schema(path: &str) -> Result<Vec<Table>, String> {
    let db = connect(path, false)?;
    let mut list = db
        .prepare("SELECT name, type = 'view' FROM sqlite_schema WHERE type IN ('table', 'view') AND name NOT LIKE 'sqlite\\_%' ESCAPE '\\' ORDER BY type, name COLLATE NOCASE")
        .map_err(fail)?;
    let names: Vec<(String, bool)> = list.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).and_then(Iterator::collect).map_err(fail)?;
    let mut info = db.prepare("SELECT name, type, pk > 0 FROM pragma_table_info(?1)").map_err(fail)?;
    Ok(names
        .into_iter()
        .map(|(name, view)| {
            // Eine Sicht auf eine gelöschte Tabelle hat keine lesbaren Spalten, soll die Liste aber nicht verhindern.
            let columns = info
                .query_map([&name], |r| Ok(Column { name: r.get(0)?, kind: r.get(1)?, key: r.get(2)? }))
                .and_then(Iterator::collect)
                .unwrap_or_default();
            Table { name, view, columns }
        })
        .collect())
}

fn cell(value: ValueRef<'_>, size: &mut usize) -> Value {
    let out = match value {
        ValueRef::Null => Value::Null,
        ValueRef::Integer(n) if n.unsigned_abs() <= SAFE_INT => json!(n),
        ValueRef::Integer(n) => json!(n.to_string()),
        ValueRef::Real(x) if x.is_finite() => json!(x),
        ValueRef::Real(x) => json!(x.to_string()),
        ValueRef::Text(bytes) => {
            let text = String::from_utf8_lossy(bytes);
            match text.char_indices().nth(MAX_CELL) {
                Some((end, _)) => json!(format!("{}…", &text[..end])),
                None => json!(text),
            }
        }
        ValueRef::Blob(bytes) => json!({ "blob": bytes.len() }),
    };
    *size += out.as_str().map_or(8, str::len);
    out
}

/// Führt alle Anweisungen nacheinander aus. Ohne `write` wird bei der ersten ändernden Anweisung
/// mit err.sqlite_readonly abgebrochen; bis dahin wurde nur gelesen.
pub fn query(path: &str, sql: &str, write: bool, cancel: &AtomicBool) -> Result<Answer, String> {
    let db = connect(path, write)?;
    cancellable(&db, cancel, || run(&db, sql, write, cancel))
}

/// Führt `work` aus und unterbricht SQLite, sobald `cancel` gesetzt wird.
fn cancellable<T>(db: &Connection, cancel: &AtomicBool, work: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    let interrupt = db.get_interrupt_handle();
    let done = AtomicBool::new(false);
    std::thread::scope(|scope| {
        // SQLite läuft im aufrufenden Thread; dieser hier bricht es auf Wunsch ab.
        let watcher = scope.spawn(|| {
            while !done.load(Ordering::Relaxed) {
                if cancel.load(Ordering::Relaxed) {
                    interrupt.interrupt();
                }
                std::thread::park_timeout(Duration::from_millis(50));
            }
        });
        let result = work();
        done.store(true, Ordering::Relaxed);
        watcher.thread().unpark();
        if cancel.load(Ordering::Relaxed) && result.is_err() {
            return Err(msg("err.sqlite_cancelled", &[]));
        }
        result
    })
}

#[derive(Debug, Serialize)]
pub struct Exported {
    /// Name der neuen Datei neben der Datenbank.
    pub name: String,
    pub rows: u64,
}

/// Speichert das vollständige Ergebnis (ohne die Grenzen der Anzeige) als neue CSV-Datei neben der
/// Datenbank. Es wird nur gelesen und nichts überschrieben.
pub fn export_csv(path: &str, sql: &str, cancel: &AtomicBool) -> Result<Exported, String> {
    let db = connect(path, false)?;
    let (target, file) = new_file(&Path::new(path).with_extension("csv")).map_err(write_failed)?;
    let result = cancellable(&db, cancel, || write_csv(&db, sql, file, cancel));
    if result.is_err() {
        // Eine halbe Datei wäre von einer vollständigen nicht zu unterscheiden.
        let _ = std::fs::remove_file(&target);
    }
    let name = target.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    result.map(|rows| Exported { name, rows })
}

fn write_failed(e: io::Error) -> String {
    msg("err.write_file", &[&e.to_string()])
}

/// Legt `wanted` neu an; ist der Name vergeben, mit angehängter Nummer.
fn new_file(wanted: &Path) -> io::Result<(PathBuf, File)> {
    let mut target = wanted.to_path_buf();
    loop {
        match File::create_new(&target) {
            Ok(file) => return Ok((target, file)),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => target = unique_path(wanted)?,
            Err(e) => return Err(e),
        }
    }
}

/// Ein Feld nach RFC 4180. NULL bleibt leer, ein leerer Text wird zu "".
fn csv_field(value: ValueRef<'_>) -> String {
    match value {
        ValueRef::Null => String::new(),
        ValueRef::Integer(n) => n.to_string(),
        ValueRef::Real(x) => serde_json::Number::from_f64(x).map_or_else(|| x.to_string(), |n| n.to_string()),
        ValueRef::Text(bytes) => csv_text(&String::from_utf8_lossy(bytes)),
        ValueRef::Blob(bytes) => bytes.iter().map(|b| format!("{b:02X}")).collect(),
    }
}

fn csv_text(text: &str) -> String {
    // Auch das Semikolon, weil manche Tabellenprogramme daran trennen.
    if text.is_empty() || text.contains([',', ';', '"', '\r', '\n']) {
        format!("\"{}\"", text.replace('"', "\"\""))
    } else {
        text.to_owned()
    }
}

fn csv_line(out: &mut impl Write, fields: impl Iterator<Item = String>) -> Result<(), String> {
    write!(out, "{}\r\n", fields.collect::<Vec<_>>().join(",")).map_err(write_failed)
}

/// Liefert die Zahl der Datenzeilen. Wie in der Anzeige zählt die letzte Anweisung mit Spalten.
fn write_csv(db: &Connection, sql: &str, file: File, cancel: &AtomicBool) -> Result<u64, String> {
    let mut out = BufWriter::new(file);
    let mut result = None;
    let mut batch = Batch::new(db, sql);
    while let Some(mut statement) = batch.next().map_err(fail)? {
        if cancel.load(Ordering::Relaxed) {
            return Err(msg("err.sqlite_cancelled", &[]));
        }
        if !statement.readonly() {
            return Err(msg("err.sqlite_readonly", &[]));
        }
        let header: Vec<String> = statement.column_names().map(csv_text).collect();
        let count = header.len();
        if count > 0 {
            // Ein früheres Ergebnis verwerfen.
            out.rewind().and_then(|()| out.get_ref().set_len(0)).map_err(write_failed)?;
            // Die Kennung am Anfang lässt Excel die Datei als UTF-8 lesen.
            out.write_all("\u{feff}".as_bytes()).map_err(write_failed)?;
            csv_line(&mut out, header.into_iter())?;
        }
        let mut written = 0;
        let mut rows = statement.raw_query();
        while let Some(row) = rows.next().map_err(fail)? {
            let fields: Vec<String> = (0..count).map(|i| row.get_ref(i).map(csv_field)).collect::<Result<_, _>>().map_err(fail)?;
            csv_line(&mut out, fields.into_iter())?;
            written += 1;
        }
        if count > 0 {
            result = Some(written);
        }
    }
    out.flush().map_err(write_failed)?;
    result.ok_or_else(|| msg("err.sqlite_no_result", &[]))
}

fn run(db: &Connection, sql: &str, write: bool, cancel: &AtomicBool) -> Result<Answer, String> {
    let mut answer = Answer::default();
    let before = db.total_changes();
    let mut batch = Batch::new(db, sql);
    while let Some(mut statement) = batch.next().map_err(fail)? {
        if cancel.load(Ordering::Relaxed) {
            return Err(msg("err.sqlite_cancelled", &[]));
        }
        let changing = !statement.readonly();
        if changing && !write {
            return Err(msg("err.sqlite_readonly", &[]));
        }
        answer.wrote |= changing;
        let columns: Vec<String> = statement.column_names().map(str::to_owned).collect();
        let count = columns.len();
        if count > 0 {
            answer.columns = columns;
            answer.rows.clear();
            answer.truncated = false;
        }
        let mut size = 0;
        let mut rows = statement.raw_query();
        while let Some(row) = rows.next().map_err(fail)? {
            if answer.rows.len() >= MAX_ROWS || answer.rows.len() * count >= MAX_CELLS || size >= MAX_RESULT {
                answer.truncated = true;
                // Ändernde Anweisungen (RETURNING) müssen zu Ende laufen.
                if changing {
                    continue;
                }
                break;
            }
            let values = (0..count).map(|i| row.get_ref(i).map(|v| cell(v, &mut size))).collect::<Result<_, _>>().map_err(fail)?;
            answer.rows.push(values);
        }
    }
    // Beim Schließen würde SQLite sonst stillschweigend alles seit BEGIN zurücknehmen.
    if !db.is_autocommit() {
        return Err(msg("err.sqlite_open_transaction", &[]));
    }
    answer.changes = db.total_changes() - before;
    Ok(answer)
}
