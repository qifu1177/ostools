//! Vorschau: SQLite-Datenbanken ansehen und SQL ausführen.
use crate::files::unique_path;
use crate::msg;
use rusqlite::types::ValueRef;
use rusqlite::{fallible_iterator::FallibleIterator, params_from_iter, Batch, Connection, OpenFlags, Statement};
use serde::{Deserialize, Serialize};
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

#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Script {
    Insert,
    Update,
    Delete,
}

/// Erzeugt je Zeile eine Anweisung für die Zeilen `first..` des Ergebnisses von `sql`. Es wird nur
/// gelesen. Die Werte kommen neu aus der Datenbank (ungekürzt); `shown` ist die Anzeige dieser
/// Zeilen und muss noch dazu passen.
pub fn script(path: &str, sql: &str, kind: Script, first: usize, shown: &[Vec<Value>], cancel: &AtomicBool) -> Result<String, String> {
    let db = connect(path, false)?;
    cancellable(&db, cancel, || {
        let mut last = None;
        let mut batch = Batch::new(&db, sql);
        while let Some(statement) = batch.next().map_err(fail)? {
            if !statement.readonly() {
                return Err(msg("err.sqlite_readonly", &[]));
            }
            if statement.column_count() > 0 {
                last = Some(statement);
            }
        }
        let statement = last.ok_or_else(|| msg("err.sqlite_no_result", &[]))?;
        write_script(&db, statement, kind, first, shown)
    })
}

/// Eine Ergebnisspalte, die unverändert aus einer Tabellenspalte stammt.
struct Source {
    index: usize,
    name: String,
    key: bool,
}

/// Die eine Tabelle, aus der das Ergebnis stammt, und ihre darin enthaltenen Spalten.
fn sources(db: &Connection, statement: &Statement<'_>) -> Result<(String, Vec<Source>), String> {
    let unclear = || msg("err.sqlite_no_table", &[]);
    let mut table: Option<String> = None;
    let mut origins = Vec::new();
    for (index, column) in statement.columns_with_metadata().enumerate() {
        // Berechnete Spalten haben keine Herkunft.
        let (Some(base), Some(from), Some(name)) = (column.database_name(), column.table_name(), column.origin_name()) else {
            continue;
        };
        if base != "main" || table.as_deref().is_some_and(|t| t != from) {
            return Err(unclear());
        }
        table = Some(from.to_owned());
        origins.push((index, name.to_owned()));
    }
    let table = table.ok_or_else(unclear)?;
    let mut info = db.prepare("SELECT name, pk > 0, hidden FROM pragma_table_xinfo(?1)").map_err(fail)?;
    let columns: Vec<(String, bool, i64)> = info.query_map([&table], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).and_then(Iterator::collect).map_err(fail)?;
    let mut found: Vec<Source> = Vec::new();
    for (index, name) in origins {
        // Berechnete Tabellenspalten (hidden) lassen sich nicht schreiben.
        let Some(&(_, key, _)) = columns.iter().find(|c| c.0 == name && c.2 == 0) else { continue };
        if found.iter().any(|s| s.name == name) {
            return Err(unclear());
        }
        found.push(Source { index, name, key });
    }
    if found.is_empty() {
        return Err(unclear());
    }
    let keys = columns.iter().filter(|c| c.1).count();
    // Ohne vollständigen Schlüssel ist keine Spalte als Schlüssel brauchbar.
    if keys == 0 || found.iter().filter(|s| s.key).count() != keys {
        found.iter_mut().for_each(|s| s.key = false);
    }
    Ok((table, found))
}

fn quote(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// Der Wert als SQL-Literal.
fn literal(value: ValueRef<'_>) -> String {
    let hex = |bytes: &[u8]| bytes.iter().map(|b| format!("{b:02X}")).collect::<String>();
    match value {
        ValueRef::Null => "NULL".to_owned(),
        ValueRef::Integer(n) => n.to_string(),
        ValueRef::Real(x) if x.is_finite() => format!("{x:?}"),
        ValueRef::Real(x) => if x > 0.0 { "9e999" } else { "-9e999" }.to_owned(),
        ValueRef::Text(bytes) => match std::str::from_utf8(bytes) {
            Ok(text) if !text.contains('\0') => format!("'{}'", text.replace('\'', "''")),
            _ => format!("CAST(X'{}' AS TEXT)", hex(bytes)),
        },
        ValueRef::Blob(bytes) => format!("X'{}'", hex(bytes)),
    }
}

/// Passt der Wert noch zur Anzeige? JavaScript unterscheidet 1 und 1.0 nicht.
fn unchanged(value: ValueRef<'_>, shown: &Value) -> bool {
    let now = cell(value, &mut 0);
    match (now.as_f64(), shown.as_f64()) {
        (Some(a), Some(b)) => (a - b).abs() <= a.abs() * 1e-15,
        _ => now == *shown,
    }
}

fn write_script(db: &Connection, mut statement: Statement<'_>, kind: Script, first: usize, shown: &[Vec<Value>]) -> Result<String, String> {
    let (table, columns) = sources(db, &statement)?;
    let (keys, others): (Vec<&Source>, Vec<&Source>) = columns.iter().partition(|c| c.key);
    if kind != Script::Insert && keys.is_empty() {
        return Err(msg("err.sqlite_no_key", &[&table]));
    }
    if kind == Script::Update && others.is_empty() {
        return Err(msg("err.sqlite_only_key", &[]));
    }
    let target = quote(&table);
    // UNION oder Selbstverknüpfung können Werte liefern, die so in keiner Zeile der Tabelle stehen.
    let conditions: Vec<String> = keys.iter().map(|c| format!("{} = ?", quote(&c.name))).chain(others.iter().map(|c| format!("{} IS ?", quote(&c.name)))).collect();
    let mut exists = match kind {
        // Ohne Schlüssel müsste jede Zeile die ganze Tabelle durchsuchen.
        Script::Insert if keys.is_empty() => None,
        _ => Some(db.prepare(&format!("SELECT 1 FROM {target} WHERE {}", conditions.join(" AND "))).map_err(fail)?),
    };
    let changed = || msg("err.sqlite_changed", &[]);
    let mut out = String::new();
    let mut rows = statement.raw_query();
    for _ in 0..first {
        rows.next().map_err(fail)?.ok_or_else(changed)?;
    }
    for expected in shown {
        let row = rows.next().map_err(fail)?.ok_or_else(changed)?;
        let value = |c: &Source| row.get_ref(c.index).map_err(fail);
        for c in &columns {
            if !expected.get(c.index).is_some_and(|e| value(c).is_ok_and(|v| unchanged(v, e))) {
                return Err(changed());
            }
        }
        if let Some(exists) = exists.as_mut() {
            // "= NULL" träfe keine, "IS NULL" womöglich mehrere Zeilen.
            let null_key = keys.iter().any(|c| matches!(value(c), Ok(ValueRef::Null)));
            if null_key && kind != Script::Insert {
                return Err(msg("err.sqlite_no_key", &[&table]));
            }
            let values = keys.iter().chain(&others).map(|c| value(c)).collect::<Result<Vec<_>, _>>()?;
            if !null_key && !exists.exists(params_from_iter(values)).map_err(fail)? {
                return Err(msg("err.sqlite_not_in_table", &[&table]));
            }
        }
        let pairs = |list: &[&Source], separator: &str| -> Result<String, String> {
            let parts = list.iter().map(|c| Ok(format!("{} = {}", quote(&c.name), literal(value(c)?))));
            Ok(parts.collect::<Result<Vec<_>, String>>()?.join(separator))
        };
        let line = match kind {
            Script::Insert => {
                let names: Vec<String> = columns.iter().map(|c| quote(&c.name)).collect();
                let values = columns.iter().map(|c| value(c).map(literal)).collect::<Result<Vec<_>, _>>()?;
                format!("INSERT INTO {target} ({}) VALUES ({});", names.join(", "), values.join(", "))
            }
            Script::Update => format!("UPDATE {target} SET {} WHERE {};", pairs(&others, ", ")?, pairs(&keys, " AND ")?),
            Script::Delete => format!("DELETE FROM {target} WHERE {};", pairs(&keys, " AND ")?),
        };
        out.push_str(&line);
        out.push('\n');
        if out.len() > MAX_RESULT {
            return Err(msg("err.sqlite_script_large", &[]));
        }
    }
    Ok(out)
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

pub(crate) fn write_failed(e: io::Error) -> String {
    msg("err.write_file", &[&e.to_string()])
}

/// Legt `wanted` neu an; ist der Name vergeben, mit angehängter Nummer.
pub(crate) fn new_file(wanted: &Path) -> io::Result<(PathBuf, File)> {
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

pub(crate) fn csv_text(text: &str) -> String {
    // Auch das Semikolon, weil manche Tabellenprogramme daran trennen.
    if text.is_empty() || text.contains([',', ';', '"', '\r', '\n']) {
        format!("\"{}\"", text.replace('"', "\"\""))
    } else {
        text.to_owned()
    }
}

pub(crate) fn csv_line(out: &mut impl Write, fields: impl Iterator<Item = String>) -> Result<(), String> {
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
