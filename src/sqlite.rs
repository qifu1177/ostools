//! Vorschau: SQLite-Datenbanken ansehen und SQL ausführen.
use crate::msg;
use rusqlite::types::ValueRef;
use rusqlite::{fallible_iterator::FallibleIterator, Batch, Connection, OpenFlags};
use serde::Serialize;
use serde_json::{json, Value};
use std::io::Read;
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
        let result = run(&db, sql, write, cancel);
        done.store(true, Ordering::Relaxed);
        watcher.thread().unpark();
        if cancel.load(Ordering::Relaxed) && result.is_err() {
            return Err(msg("err.sqlite_cancelled", &[]));
        }
        result
    })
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
