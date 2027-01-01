//! PostgreSQL: SQL-Skripte auf einem Server ausführen und die Datenbankstruktur lesen.
use crate::msg;
use futures_util::StreamExt;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{verify_tls12_signature, verify_tls13_signature, CryptoProvider};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{ClientConfig, DigitallySignedStruct, SignatureScheme};
use rustls_platform_verifier::BuilderVerifierExt;
use serde::{Deserialize, Serialize};
use std::error::Error as _;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio_postgres::config::SslMode;
use tokio_postgres::error::ErrorPosition;
use tokio_postgres::{Client, Config, SimpleQueryMessage};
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

/// Führt das Skript auf einer eigenen Verbindung aus. Ohne BEGIN/COMMIT ist es für den Server eine
/// einzige Transaktion: Bei einem Fehler bleibt nichts davon bestehen.
pub fn run(target: &Target, sql: &str, cancel: &AtomicBool) -> Result<Outcome, String> {
    session(target, cancel, async |client| script(client, sql).await)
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
            done.map_err(|_| msg("err.pg_timeout", &[]))?.map_err(|e| fail(&e, ""))?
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
    let failed = |e: tokio_postgres::Error| fail(&e, "");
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

async fn script(client: &Client, sql: &str) -> Result<Outcome, String> {
    let failed = |e: tokio_postgres::Error| fail(&e, sql);
    let stream = client.simple_query_raw(sql).await.map_err(failed)?;
    tokio::pin!(stream);
    let mut out = Outcome::default();
    let mut set = Set::default();
    let (mut size, mut cells) = (0, 0);
    while let Some(message) = stream.next().await {
        match message.map_err(failed)? {
            SimpleQueryMessage::RowDescription(columns) => set.columns = columns.iter().map(|c| c.name().to_owned()).collect(),
            SimpleQueryMessage::Row(row) => {
                if out.sets.len() >= MAX_SETS || set.rows.len() >= MAX_ROWS || cells >= MAX_CELLS || size >= MAX_RESULT {
                    set.truncated = true;
                    continue;
                }
                let mut values = Vec::with_capacity(row.len());
                for i in 0..row.len() {
                    let value = row.try_get(i).map_err(failed)?.map(shorten);
                    size += value.as_ref().map_or(4, String::len);
                    values.push(value);
                }
                cells += values.len();
                set.rows.push(values);
            }
            SimpleQueryMessage::CommandComplete(affected) => {
                set.affected = affected;
                out.statements += 1;
                let done = std::mem::take(&mut set);
                if out.sets.len() < MAX_SETS {
                    out.sets.push(done);
                }
            }
            _ => {}
        }
    }
    // In einem offenen BEGIN gilt noch dessen Startzeit. Beim Trennen würde alles seitdem zurückgenommen.
    let open = client.simple_query("SELECT now() <> statement_timestamp()").await.map_err(failed)?;
    if open.iter().any(|m| matches!(m, SimpleQueryMessage::Row(row) if row.get(0) == Some("t"))) {
        return Err(msg("err.pg_open_transaction", &[]));
    }
    Ok(out)
}

fn shorten(text: &str) -> String {
    match text.char_indices().nth(MAX_CELL) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text.to_owned(),
    }
}

/// Fehlermeldung des Servers, wenn möglich mit der Zeile im Skript.
fn fail(e: &tokio_postgres::Error, sql: &str) -> String {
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
        Some(ErrorPosition::Original(at)) => {
            let line = 1 + sql.chars().take((*at as usize).saturating_sub(1)).filter(|c| *c == '\n').count();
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
