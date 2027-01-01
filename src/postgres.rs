//! PostgreSQL: SQL-Skripte auf einem Server ausführen und die Datenbankstruktur lesen.
use crate::msg;
use crate::sqlite::{csv_line, csv_text, new_file, write_failed, Exported, Script};
use futures_util::StreamExt;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{verify_tls12_signature, verify_tls13_signature, CryptoProvider};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{ClientConfig, DigitallySignedStruct, SignatureScheme};
use rustls_platform_verifier::BuilderVerifierExt;
use serde::{Deserialize, Serialize};
use std::error::Error as _;
use std::fs::File;
use std::io::{BufWriter, Seek, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio_postgres::config::SslMode;
use tokio_postgres::error::{ErrorPosition, SqlState};
use tokio_postgres::types::Type;
use tokio_postgres::{Client, Config, SimpleQueryMessage, Statement};
use tokio_postgres_rustls::MakeRustlsConnect;

/// Mehr Zeilen je Ergebnis würden die Oberfläche ausbremsen.
pub const MAX_ROWS: usize = 1000;
/// Mehr Ergebnisse (je Anweisung eines) werden nur noch gezählt.
pub const MAX_SETS: usize = 100;
/// Längere Texte werden in der Anzeige gekürzt.
const MAX_CELL: usize = 10_000;
/// Obergrenzen für Text und Felder aller Ergebnisse zusammen.
const MAX_RESULT: usize = 5 * 1024 * 1024;
const MAX_CELLS: usize = 50_000;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Deserialize)]
pub struct Target {
    pub host: String,
    pub port: u16,
    /// Leer: wie der Benutzer.
    pub database: String,
    pub user: String,
    pub password: String,
    pub tls: Tls,
}

#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Tls {
    Disable,
    /// Verschlüsselt, wenn der Server es anbietet, ohne Prüfung des Zertifikats (wie psql).
    Prefer,
    /// Verschlüsselung und gültiges Zertifikat sind Pflicht.
    Verify,
}

/// Ergebnis einer Anweisung.
#[derive(Debug, Default, Serialize)]
pub struct Set {
    /// Leer, wenn die Anweisung keine Zeilen liefert.
    pub columns: Vec<String>,
    /// Werte in der Textform des Servers, None für NULL.
    pub rows: Vec<Vec<Option<String>>>,
    pub truncated: bool,
    /// Vom Server gemeldete Zahl der Zeilen.
    pub affected: u64,
}

#[derive(Debug, Default, Serialize)]
pub struct Outcome {
    /// Die ersten MAX_SETS Ergebnisse.
    pub sets: Vec<Set>,
    /// Zahl aller ausgeführten Anweisungen.
    pub statements: usize,
    /// Mit Schreiberlaubnis ausgeführt.
    pub wrote: bool,
}

/// Tabelle oder View mit ihren Spalten.
#[derive(Debug, Serialize)]
pub struct Table {
    pub schema: String,
    pub name: String,
    pub view: bool,
    pub columns: Vec<Column>,
}

#[derive(Debug, Serialize)]
pub struct Column {
    pub name: String,
    pub kind: String,
    /// Teil des Primärschlüssels.
    pub key: bool,
    pub not_null: bool,
}

/// Ohne Systemschemas; von partitionierten Tabellen nur die übergeordnete.
const STRUCTURE: &str = "
    SELECT n.nspname, c.relname, c.relkind IN ('v', 'm'), a.attname, format_type(a.atttypid, a.atttypmod),
           coalesce(a.attnum = ANY(i.indkey[0:i.indnkeyatts - 1]), false), a.attnotnull
    FROM pg_class c
    JOIN pg_namespace n ON n.oid = c.relnamespace
    LEFT JOIN pg_attribute a ON a.attrelid = c.oid AND a.attnum > 0 AND NOT a.attisdropped
    LEFT JOIN pg_index i ON i.indrelid = c.oid AND i.indisprimary
    WHERE c.relkind IN ('r', 'p', 'v', 'm', 'f') AND NOT c.relispartition
      AND n.nspname <> 'information_schema' AND n.nspname !~ '^pg_'
    ORDER BY n.nspname, c.relname, a.attnum";

/// Führt das Skript auf einer eigenen Verbindung aus. Ohne `write` wird nur gelesen und bei der ersten
/// ändernden Anweisung mit err.pg_readonly abgebrochen. Mit `write` ist ein Skript ohne BEGIN/COMMIT für
/// den Server eine einzige Transaktion: Bei einem Fehler bleibt nichts davon bestehen.
pub fn run(target: &Target, sql: &str, write: bool, cancel: &AtomicBool) -> Result<Outcome, String> {
    session(target, cancel, async |client| if write { script_write(client, sql).await } else { script_read(client, sql, cancel).await })
}

/// Verbindet und liest Tabellen und Views der Datenbank.
pub fn structure(target: &Target, cancel: &AtomicBool) -> Result<Vec<Table>, String> {
    session(target, cancel, tables)
}

async fn cancelled(cancel: &AtomicBool) {
    while !cancel.load(Ordering::Relaxed) {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// Eigene Verbindung für einen Auftrag, über cancel abbrechbar.
fn session<T>(target: &Target, cancel: &AtomicBool, work: impl AsyncFnOnce(&Client) -> Result<T, String>) -> Result<T, String> {
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|e| msg("err.pg", &[&e.to_string()]))?;
    let result = runtime.block_on(execute(target, cancel, work));
    if result.is_err() && cancel.load(Ordering::Relaxed) {
        return Err(msg("err.pg_cancelled", &[]));
    }
    result
}

async fn execute<T>(target: &Target, cancel: &AtomicBool, work: impl AsyncFnOnce(&Client) -> Result<T, String>) -> Result<T, String> {
    let tls = connector(target.tls)?;
    let mut config = Config::new();
    config.host(&target.host).port(target.port).user(&target.user).password(&target.password).application_name("Harbormaster");
    if !target.database.is_empty() {
        config.dbname(&target.database);
    }
    config.ssl_mode(match target.tls {
        Tls::Disable => SslMode::Disable,
        Tls::Prefer => SslMode::Prefer,
        Tls::Verify => SslMode::Require,
    });
    let (client, connection) = tokio::select! {
        done = tokio::time::timeout(CONNECT_TIMEOUT, config.connect(tls.clone())) => {
            done.map_err(|_| msg("err.pg_timeout", &[]))?.map_err(|e| fail(&e, "", 0))?
        }
        () = cancelled(cancel) => return Err(msg("err.pg_cancelled", &[])),
    };
    let connection = tokio::spawn(connection);

    let token = client.cancel_token();
    let result = {
        let work = work(&client);
        tokio::pin!(work);
        tokio::select! {
            done = &mut work => done,
            () = cancelled(cancel) => {
                // Danach auf die Antwort warten: Das Skript kann gerade noch fertig geworden sein.
                let _ = token.cancel_query(tls).await;
                work.await
            }
        }
    };
    // Meldet die Verbindung ordentlich ab.
    drop(client);
    let _ = tokio::time::timeout(Duration::from_secs(2), connection).await;
    result
}

async fn tables(client: &Client) -> Result<Vec<Table>, String> {
    let failed = |e: tokio_postgres::Error| fail(&e, "", 0);
    let mut tables: Vec<Table> = Vec::new();
    for row in client.query(STRUCTURE, &[]).await.map_err(failed)? {
        let (schema, name): (String, String) = (row.get(0), row.get(1));
        if tables.last().is_none_or(|t| t.schema != schema || t.name != name) {
            tables.push(Table { schema, name, view: row.get(2), columns: Vec::new() });
        }
        // Eine Tabelle ohne Spalten liefert eine Zeile mit NULL.
        if let (Some(column), Some(table)) = (row.get::<_, Option<String>>(3), tables.last_mut()) {
            table.columns.push(Column { name: column, kind: row.get(4), key: row.get(5), not_null: row.get(6) });
        }
    }
    Ok(tables)
}

/// Sammelt die Ergebnisse; die Grenzen gelten für alle zusammen.
#[derive(Default)]
struct Collector {
    out: Outcome,
    size: usize,
    cells: usize,
}

impl Collector {
    async fn add(&mut self, client: &Client, sql: &str) -> Result<(), tokio_postgres::Error> {
        let stream = client.simple_query_raw(sql).await?;
        tokio::pin!(stream);
        let mut set = Set::default();
        while let Some(message) = stream.next().await {
            match message? {
                SimpleQueryMessage::RowDescription(columns) => set.columns = columns.iter().map(|c| c.name().to_owned()).collect(),
                SimpleQueryMessage::Row(row) => {
                    if self.out.sets.len() >= MAX_SETS || set.rows.len() >= MAX_ROWS || self.cells >= MAX_CELLS || self.size >= MAX_RESULT {
                        set.truncated = true;
                        continue;
                    }
                    let mut values = Vec::with_capacity(row.len());
                    for i in 0..row.len() {
                        let value = row.try_get(i)?.map(shorten);
                        self.size += value.as_ref().map_or(4, String::len);
                        values.push(value);
                    }
                    self.cells += values.len();
                    set.rows.push(values);
                }
                SimpleQueryMessage::CommandComplete(affected) => {
                    set.affected = affected;
                    self.out.statements += 1;
                    let done = std::mem::take(&mut set);
                    if self.out.sets.len() < MAX_SETS {
                        self.out.sets.push(done);
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }
}

async fn script_write(client: &Client, sql: &str) -> Result<Outcome, String> {
    let failed = |e: tokio_postgres::Error| fail(&e, sql, 0);
    let mut found = Collector::default();
    found.add(client, sql).await.map_err(failed)?;
    // In einem offenen BEGIN gilt noch dessen Startzeit. Beim Trennen würde alles seitdem zurückgenommen.
    let open = client.simple_query("SELECT now() <> statement_timestamp()").await.map_err(failed)?;
    if open.iter().any(|m| matches!(m, SimpleQueryMessage::Row(row) if row.get(0) == Some("t"))) {
        return Err(msg("err.pg_open_transaction", &[]));
    }
    found.out.wrote = true;
    Ok(found.out)
}

/// Anweisungen, mit denen sich die Nur-Lesen-Transaktion nicht verlassen lässt.
const READS: [&str; 8] = ["select", "with", "values", "table", "show", "explain", "set", "reset"];

struct Part<'a> {
    /// Beginn im Skript (Byte).
    at: usize,
    text: &'a str,
    /// Erstes Wort, klein geschrieben.
    word: String,
}

/// Zerlegt an Semikolons außerhalb von Texten, Namen und Kommentaren. Anweisungen ohne Inhalt entfallen.
/// Ob ein Teil wirklich nur eine Anweisung ist, prüft danach der Server (prepare).
fn statements(sql: &str) -> Vec<Part<'_>> {
    let bytes = sql.as_bytes();
    let name = |b: u8| b.is_ascii_alphanumeric() || b == b'_' || b >= 0x80;
    // Ende (hinter `close`) ab `from`, sonst das Ende des Skripts.
    let after = |from: usize, close: &str| sql[from..].find(close).map_or(sql.len(), |n| from + n + close.len());
    let mut parts = Vec::new();
    let (mut i, mut begin, mut code) = (0, 0, None);
    let push = |parts: &mut Vec<(usize, usize, String)>, begin: usize, end: usize, code: Option<usize>| {
        if let Some(code) = code {
            let word = sql[code..end].chars().take_while(char::is_ascii_alphabetic).collect::<String>().to_ascii_lowercase();
            parts.push((begin, end, word));
        }
    };
    let mut found = Vec::new();
    while i < bytes.len() {
        let (b, next) = (bytes[i], bytes.get(i + 1).copied());
        if b == b'-' && next == Some(b'-') {
            i = after(i, "\n");
        } else if b == b'/' && next == Some(b'*') {
            // Blockkommentare dürfen verschachtelt sein.
            let mut depth = 0;
            while i < bytes.len() {
                match (bytes[i], bytes.get(i + 1)) {
                    (b'/', Some(b'*')) => (depth, i) = (depth + 1, i + 2),
                    (b'*', Some(b'/')) => (depth, i) = (depth - 1, i + 2),
                    _ => i += 1,
                }
                if depth == 0 {
                    break;
                }
            }
        } else if b == b';' {
            push(&mut found, begin, i, code.take());
            i += 1;
            begin = i;
        } else {
            if code.is_none() && !b.is_ascii_whitespace() && b != b'(' {
                code = Some(i);
            }
            i = match b {
                b'\'' => {
                    // In E'…' maskiert der Rückstrich.
                    let escapes = i > 0 && bytes[i - 1].eq_ignore_ascii_case(&b'e') && (i < 2 || !name(bytes[i - 2]));
                    let mut j = i + 1;
                    while j < bytes.len() {
                        match bytes[j] {
                            b'\\' if escapes => j += 2,
                            b'\'' if bytes.get(j + 1) == Some(&b'\'') => j += 2,
                            b'\'' => break,
                            _ => j += 1,
                        }
                    }
                    j + 1
                }
                b'"' => after(i + 1, "\""),
                b'$' if i == 0 || !name(bytes[i - 1]) => {
                    let tag = bytes[i + 1..].iter().take_while(|&&b| name(b)).count();
                    let end = i + tag + 2;
                    // $1 ist ein Parameter, keine Dollar-Anführung.
                    if bytes.get(end - 1) == Some(&b'$') && !next.is_some_and(|b| b.is_ascii_digit()) {
                        after(end, &sql[i..end])
                    } else {
                        i + 1
                    }
                }
                _ => i + 1,
            };
        }
    }
    push(&mut found, begin, sql.len(), code);
    parts.extend(found.into_iter().map(|(at, end, word)| Part { at, text: &sql[at..end], word }));
    parts
}

/// Öffnet die Transaktion, in der nur gelesen werden kann.
async fn read_only(client: &Client) -> Result<(), String> {
    // Nach der ersten Abfrage lässt der Server kein Umschalten auf READ WRITE mehr zu.
    client.batch_execute("BEGIN READ ONLY; SELECT 1").await.map_err(|e| fail(&e, "", 0))
}

/// Prüft eine Anweisung vor dem Ausführen in der Nur-Lesen-Transaktion.
async fn check(client: &Client, sql: &str, part: &Part<'_>, cancel: &AtomicBool) -> Result<Statement, String> {
    if cancel.load(Ordering::Relaxed) {
        return Err(msg("err.pg_cancelled", &[]));
    }
    // CREATE FUNCTION … BEGIN ATOMIC enthält Semikolons und lässt sich zerlegt nicht prüfen.
    if part.word == "create" {
        return Err(msg("err.pg_readonly", &[]));
    }
    // prepare nimmt genau eine Anweisung an und meldet Schreibfehler, bevor nach Erlaubnis gefragt wird.
    let statement = client.prepare(part.text).await.map_err(|e| fail(&e, sql, part.at))?;
    if !READS.contains(&part.word.as_str()) {
        return Err(msg("err.pg_readonly", &[]));
    }
    Ok(statement)
}

async fn script_read(client: &Client, sql: &str, cancel: &AtomicBool) -> Result<Outcome, String> {
    read_only(client).await?;
    let mut found = Collector::default();
    for part in statements(sql) {
        check(client, sql, &part, cancel).await?;
        found.add(client, part.text).await.map_err(|e| fail(&e, sql, part.at))?;
    }
    Ok(found.out)
}

/// Eine Ergebnisspalte, die unverändert aus einer Tabellenspalte stammt.
struct Source {
    index: usize,
    name: String,
    kind: Type,
    key: bool,
    /// GENERATED ALWAYS AS IDENTITY
    identity: bool,
}

/// Die eine Tabelle, aus der das Ergebnis stammt.
struct Origin {
    plain: String,
    quoted: String,
    columns: Vec<Source>,
}

const ORIGIN: &str = "
    SELECT n.nspname, c.relname, a.attnum, a.attname, coalesce(a.attnum = ANY(i.indkey[0:i.indnkeyatts - 1]), false),
           a.attgenerated <> '', a.attidentity = 'a'
    FROM pg_class c
    JOIN pg_namespace n ON n.oid = c.relnamespace
    JOIN pg_attribute a ON a.attrelid = c.oid AND a.attnum > 0 AND NOT a.attisdropped
    LEFT JOIN pg_index i ON i.indrelid = c.oid AND i.indisprimary
    WHERE c.oid = $1";

fn quote(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

async fn origin(client: &Client, statement: &Statement) -> Result<Origin, String> {
    let unclear = || msg("err.sqlite_no_table", &[]);
    let mut table = None;
    let mut taken = Vec::new();
    for (index, column) in statement.columns().iter().enumerate() {
        // Berechnete Spalten haben keine Herkunft.
        let (Some(oid), Some(number)) = (column.table_oid(), column.column_id()) else { continue };
        if table.is_some_and(|t| t != oid) {
            return Err(unclear());
        }
        table = Some(oid);
        taken.push((index, number, column.type_().clone()));
    }
    let table = table.ok_or_else(unclear)?;
    let rows = client.query(ORIGIN, &[&table]).await.map_err(|e| fail(&e, "", 0))?;
    let mut columns: Vec<Source> = Vec::new();
    for (index, number, kind) in taken {
        // Systemspalten und berechnete Tabellenspalten lassen sich nicht schreiben.
        let Some(row) = rows.iter().find(|r| r.get::<_, i16>(2) == number && !r.get::<_, bool>(5)) else { continue };
        let name: String = row.get(3);
        if columns.iter().any(|c| c.name == name) {
            return Err(unclear());
        }
        columns.push(Source { index, name, kind, key: row.get(4), identity: row.get(6) });
    }
    if columns.is_empty() {
        return Err(unclear());
    }
    let (schema, name): (String, String) = (rows[0].get(0), rows[0].get(1));
    let keys = rows.iter().filter(|r| r.get::<_, bool>(4)).count();
    // Ohne vollständigen Schlüssel ist keine Spalte als Schlüssel brauchbar.
    if keys == 0 || columns.iter().filter(|c| c.key).count() != keys {
        columns.iter_mut().for_each(|c| c.key = false);
    }
    Ok(Origin { quoted: format!("{}.{}", quote(&schema), quote(&name)), plain: format!("{schema}.{name}"), columns })
}

/// Der Wert in der Textform des Servers als SQL-Literal.
fn literal(value: Option<&str>, kind: &Type) -> String {
    let Some(text) = value else { return "NULL".to_owned() };
    let number = [Type::INT2, Type::INT4, Type::INT8, Type::OID, Type::FLOAT4, Type::FLOAT8, Type::NUMERIC].contains(kind);
    match text {
        "t" if *kind == Type::BOOL => "TRUE".to_owned(),
        "f" if *kind == Type::BOOL => "FALSE".to_owned(),
        _ if number && text.parse::<f64>().is_ok_and(f64::is_finite) => text.to_owned(),
        _ => format!("'{}'", text.replace('\'', "''")),
    }
}

/// Die Werte der ersten Zeilen `first..first + count` eines Ergebnisses, ungekürzt.
async fn values(client: &Client, sql: &str, first: usize, count: usize) -> Result<Vec<Vec<Option<String>>>, tokio_postgres::Error> {
    let stream = client.simple_query_raw(sql).await?;
    tokio::pin!(stream);
    let (mut rows, mut skip) = (Vec::new(), first);
    while rows.len() < count {
        let Some(message) = stream.next().await else { break };
        if let SimpleQueryMessage::Row(row) = message? {
            if skip > 0 {
                skip -= 1;
                continue;
            }
            rows.push((0..row.len()).map(|i| row.try_get(i).map(|v| v.map(str::to_owned))).collect::<Result<_, _>>()?);
        }
    }
    Ok(rows)
}

/// Erzeugt je Zeile eine Anweisung für die Zeilen `first..` des Ergebnisses der Anweisung `index` (ab 0)
/// von `sql`. Es wird nur gelesen. Die Werte kommen neu vom Server (ungekürzt); `shown` ist die Anzeige
/// dieser Zeilen und muss noch dazu passen.
#[allow(clippy::too_many_arguments)] // jedes Argument ist ein eigenes Feld des Aufrufs aus der Oberfläche
pub fn script(target: &Target, sql: &str, index: usize, kind: Script, first: usize, shown: &[Vec<Option<String>>], cancel: &AtomicBool) -> Result<String, String> {
    session(target, cancel, async |client| {
        read_only(client).await?;
        let parts = statements(sql);
        let part = parts.get(index).ok_or_else(|| msg("err.sqlite_no_result", &[]))?;
        for earlier in &parts[..index] {
            check(client, sql, earlier, cancel).await?;
            client.batch_execute(earlier.text).await.map_err(|e| fail(&e, sql, earlier.at))?;
        }
        let statement = check(client, sql, part, cancel).await?;
        let table = origin(client, &statement).await?;
        let rows = values(client, part.text, first, shown.len()).await.map_err(|e| fail(&e, sql, part.at))?;
        write_script(client, &table, kind, &rows, shown, cancel).await
    })
}

async fn write_script(client: &Client, table: &Origin, kind: Script, rows: &[Vec<Option<String>>], shown: &[Vec<Option<String>>], cancel: &AtomicBool) -> Result<String, String> {
    let (keys, others): (Vec<&Source>, Vec<&Source>) = table.columns.iter().partition(|c| c.key);
    // Werte einer IDENTITY-ALWAYS-Spalte lassen sich nicht ändern.
    let settable: Vec<&Source> = others.iter().copied().filter(|c| !c.identity).collect();
    if kind != Script::Insert && keys.is_empty() {
        return Err(msg("err.sqlite_no_key", &[&table.plain]));
    }
    if kind == Script::Update && settable.is_empty() {
        return Err(msg("err.sqlite_only_key", &[]));
    }
    let changed = || msg("err.sqlite_changed", &[]);
    if rows.len() != shown.len() {
        return Err(changed());
    }
    let mut out = String::new();
    for (row, expected) in rows.iter().zip(shown) {
        if cancel.load(Ordering::Relaxed) {
            return Err(msg("err.pg_cancelled", &[]));
        }
        let value = |c: &Source| row.get(c.index).and_then(|v| v.as_deref());
        if table.columns.iter().any(|c| expected.get(c.index).map(|v| v.as_deref()) != Some(value(c).map(shorten).as_deref())) {
            return Err(changed());
        }
        let pairs = |list: &[&Source], separator: &str| {
            list.iter().map(|c| format!("{} = {}", quote(&c.name), literal(value(c), &c.kind))).collect::<Vec<_>>().join(separator)
        };
        let null_key = keys.iter().any(|c| value(c).is_none());
        if null_key && kind != Script::Insert {
            return Err(msg("err.sqlite_no_key", &[&table.plain]));
        }
        // Verknüpfungen können Werte liefern, die so in keiner Zeile der Tabelle stehen. Ohne Schlüssel
        // lässt sich das nicht prüfen.
        if !keys.is_empty() && !null_key {
            let names: Vec<String> = table.columns.iter().map(|c| quote(&c.name)).collect();
            let query = format!("SELECT {} FROM {} WHERE {}", names.join(", "), table.quoted, pairs(&keys, " AND "));
            let found = values(client, &query, 0, 1).await.map_err(|e| fail(&e, "", 0))?;
            let wanted: Vec<Option<String>> = table.columns.iter().map(|c| value(c).map(str::to_owned)).collect();
            if found.first() != Some(&wanted) {
                return Err(msg("err.sqlite_not_in_table", &[&table.plain]));
            }
        }
        let line = match kind {
            Script::Insert => {
                let names: Vec<String> = table.columns.iter().map(|c| quote(&c.name)).collect();
                let list: Vec<String> = table.columns.iter().map(|c| literal(value(c), &c.kind)).collect();
                let overriding = if table.columns.iter().any(|c| c.identity) { " OVERRIDING SYSTEM VALUE" } else { "" };
                format!("INSERT INTO {} ({}){overriding} VALUES ({});", table.quoted, names.join(", "), list.join(", "))
            }
            Script::Update => format!("UPDATE {} SET {} WHERE {};", table.quoted, pairs(&settable, ", "), pairs(&keys, " AND ")),
            Script::Delete => format!("DELETE FROM {} WHERE {};", table.quoted, pairs(&keys, " AND ")),
        };
        out.push_str(&line);
        out.push('\n');
        if out.len() > MAX_RESULT {
            return Err(msg("err.sqlite_script_large", &[]));
        }
    }
    Ok(out)
}

/// Speichert das vollständige Ergebnis der letzten Anweisung mit Spalten als neue CSV-Datei in `folder`.
/// Es wird nur gelesen und nichts überschrieben.
pub fn export_csv(target: &Target, sql: &str, folder: &Path, cancel: &AtomicBool) -> Result<Exported, String> {
    let database = if target.database.is_empty() { &target.user } else { &target.database };
    // Der Name darf nicht aus dem Ordner herausführen.
    let stem: String = database.chars().map(|c| if c.is_alphanumeric() || "-_".contains(c) { c } else { '_' }).collect();
    let (path, file) = new_file(&folder.join(format!("{stem}.csv"))).map_err(write_failed)?;
    let result = session(target, cancel, async |client| write_csv(client, sql, file, cancel).await);
    if result.is_err() {
        // Eine halbe Datei wäre von einer vollständigen nicht zu unterscheiden.
        let _ = std::fs::remove_file(&path);
    }
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    result.map(|rows| Exported { name, rows })
}

async fn write_csv(client: &Client, sql: &str, file: File, cancel: &AtomicBool) -> Result<u64, String> {
    read_only(client).await?;
    let mut out = BufWriter::new(file);
    let mut result = None;
    for part in statements(sql) {
        let failed = |e: tokio_postgres::Error| fail(&e, sql, part.at);
        let statement = check(client, sql, &part, cancel).await?;
        if statement.columns().is_empty() {
            client.batch_execute(part.text).await.map_err(failed)?;
            continue;
        }
        // Ein früheres Ergebnis verwerfen.
        out.rewind().and_then(|()| out.get_ref().set_len(0)).map_err(write_failed)?;
        // Die Kennung am Anfang lässt Excel die Datei als UTF-8 lesen.
        out.write_all("\u{feff}".as_bytes()).map_err(write_failed)?;
        csv_line(&mut out, statement.columns().iter().map(|c| csv_text(c.name())))?;
        let mut written = 0;
        let stream = client.simple_query_raw(part.text).await.map_err(failed)?;
        tokio::pin!(stream);
        while let Some(message) = stream.next().await {
            if let SimpleQueryMessage::Row(row) = message.map_err(failed)? {
                let mut fields = Vec::with_capacity(row.len());
                for i in 0..row.len() {
                    // NULL bleibt leer, ein leerer Text wird zu "".
                    fields.push(row.try_get(i).map_err(failed)?.map_or_else(String::new, csv_text));
                }
                csv_line(&mut out, fields.into_iter())?;
                written += 1;
            }
        }
        result = Some(written);
    }
    out.flush().map_err(write_failed)?;
    result.ok_or_else(|| msg("err.sqlite_no_result", &[]))
}

fn shorten(text: &str) -> String {
    match text.char_indices().nth(MAX_CELL) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text.to_owned(),
    }
}

/// Fehlermeldung des Servers, wenn möglich mit der Zeile im Skript. `at`: Beginn der Anweisung darin.
fn fail(e: &tokio_postgres::Error, sql: &str, at: usize) -> String {
    if e.code() == Some(&SqlState::READ_ONLY_SQL_TRANSACTION) {
        return msg("err.pg_readonly", &[]);
    }
    let Some(db) = e.as_db_error() else {
        // Die eigentliche Ursache steckt oft erst in der Quelle.
        let mut text = e.to_string();
        let mut source = e.source();
        while let Some(cause) = source {
            text = format!("{text}: {cause}");
            source = cause.source();
        }
        // COPY … FROM STDIN / TO STDOUT braucht ein eigenes Protokoll, das hier fehlt.
        if text.starts_with("unexpected message") {
            return msg("err.pg_copy", &[]);
        }
        return msg("err.pg", &[&text]);
    };
    let text = [Some(db.message()), db.detail(), db.hint()].into_iter().flatten().collect::<Vec<_>>().join(" – ");
    match db.position() {
        // Die Position zählt Zeichen ab 1.
        Some(ErrorPosition::Original(position)) => {
            let before = sql[..at].chars().chain(sql[at..].chars().take((*position as usize).saturating_sub(1)));
            let line = 1 + before.filter(|c| *c == '\n').count();
            msg("err.pg_line", &[&line.to_string(), &text])
        }
        _ => msg("err.pg", &[&text]),
    }
}

fn connector(mode: Tls) -> Result<MakeRustlsConnect, String> {
    let failed = |e: rustls::Error| msg("err.pg", &[&e.to_string()]);
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let builder = ClientConfig::builder_with_provider(provider.clone()).with_safe_default_protocol_versions().map_err(failed)?;
    let config = if mode == Tls::Verify {
        builder.with_platform_verifier().map_err(failed)?.with_no_client_auth()
    } else {
        builder.dangerous().with_custom_certificate_verifier(Arc::new(AnyCertificate(provider))).with_no_client_auth()
    };
    Ok(MakeRustlsConnect::new(config))
}

/// Für Tls::Prefer: nimmt jedes Zertifikat an, prüft aber die Signaturen des Handshakes.
#[derive(Debug)]
struct AnyCertificate(Arc<CryptoProvider>);

impl ServerCertVerifier for AnyCertificate {
    fn verify_server_cert(&self, _: &CertificateDer<'_>, _: &[CertificateDer<'_>], _: &ServerName<'_>, _: &[u8], _: UnixTime) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }
    fn verify_tls12_signature(&self, message: &[u8], cert: &CertificateDer<'_>, dss: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls12_signature(message, cert, dss, &self.0.signature_verification_algorithms)
    }
    fn verify_tls13_signature(&self, message: &[u8], cert: &CertificateDer<'_>, dss: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls13_signature(message, cert, dss, &self.0.signature_verification_algorithms)
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}
