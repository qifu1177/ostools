//! API-Test: HTTP-Anfragen senden und Swagger-/OpenAPI-Beschreibungen einlesen.
use crate::msg;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::io::Read;
use std::time::{Duration, Instant};
use ureq::tls::{RootCerts, TlsConfig};
use ureq::{http, Agent, ResponseExt};
use url::Url;

/// Längere Antworten werden gekürzt angezeigt.
pub const MAX_BODY: u64 = 2 * 1024 * 1024;
/// Beschreibungen großer APIs sind mehrere MB lang.
const MAX_SPEC: u64 = 20 * 1024 * 1024;
const METHODS: [&str; 7] = ["get", "post", "put", "patch", "delete", "head", "options"];

#[derive(Debug, Default, Deserialize)]
pub struct Request {
    pub method: String,
    pub url: String,
    #[serde(default)]
    pub headers: Vec<(String, String)>,
    #[serde(default)]
    pub body: String,
    /// Ersetzt `body`, etwa ein fertiges multipart/form-data mit Dateien.
    #[serde(default)]
    pub raw: Option<Vec<u8>>,
}

#[derive(Debug, Serialize)]
pub struct Response {
    pub status: u16,
    pub reason: String,
    pub headers: Vec<(String, String)>,
    /// Leer, wenn die Antwort kein Text ist.
    pub body: String,
    pub binary: bool,
    pub truncated: bool,
    /// Gelesene Bytes (höchstens MAX_BODY).
    pub size: u64,
    pub ms: u64,
}

struct Raw {
    /// Adresse nach allen Weiterleitungen.
    url: String,
    status: http::StatusCode,
    headers: Vec<(String, String)>,
    bytes: Vec<u8>,
    truncated: bool,
}

fn fetch(req: &Request, limit: u64) -> Result<Raw, String> {
    let url = req.url.trim();
    let lower = url.to_ascii_lowercase();
    if !lower.starts_with("http://") && !lower.starts_with("https://") {
        return Err(msg("err.api_url", &[url]));
    }
    let fail = |e: &dyn std::fmt::Display| msg("err.api_send", &[&e.to_string()]);
    let agent: Agent = Agent::config_builder()
        .http_status_as_error(false)
        .allow_non_standard_methods(true)
        .timeout_global(Some(Duration::from_secs(30)))
        // Zertifikate wie das System prüfen, damit auch firmeneigene gelten
        .tls_config(TlsConfig::builder().root_certs(RootCerts::PlatformVerifier).build())
        .user_agent("Hafenmeister")
        .build()
        .into();
    let mut builder = http::Request::builder().method(req.method.as_str()).uri(url);
    for (name, value) in &req.headers {
        builder = builder.header(name.trim(), value.trim());
    }
    // POST, PUT und PATCH brauchen auch leer eine Länge, sonst schickt ureq sie in Stücken (chunked).
    let body = req.raw.as_deref().unwrap_or(req.body.as_bytes());
    let response = if body.is_empty() && !["POST", "PUT", "PATCH"].contains(&req.method.as_str()) {
        agent.run(builder.body(()).map_err(|e| fail(&e))?)
    } else {
        agent.run(builder.body(body).map_err(|e| fail(&e))?)
    };
    let mut response = response.map_err(|e| fail(&e))?;
    let url = response.get_uri().to_string();
    let status = response.status();
    let headers = response.headers().iter().map(|(n, v)| (n.to_string(), String::from_utf8_lossy(v.as_bytes()).into_owned())).collect();
    let mut bytes = Vec::new();
    response.body_mut().as_reader().take(limit + 1).read_to_end(&mut bytes).map_err(|e| fail(&e))?;
    let truncated = bytes.len() as u64 > limit;
    bytes.truncate(limit as usize);
    Ok(Raw { url, status, headers, bytes, truncated })
}

pub fn send(req: &Request) -> Result<Response, String> {
    let start = Instant::now();
    let raw = fetch(req, MAX_BODY)?;
    let ms = start.elapsed().as_millis() as u64;
    let size = raw.bytes.len() as u64;
    let binary = raw.bytes.contains(&0) || std::str::from_utf8(&raw.bytes).is_err_and(|e| !raw.truncated || e.error_len().is_some());
    Ok(Response {
        status: raw.status.as_u16(),
        reason: raw.status.canonical_reason().unwrap_or_default().into(),
        headers: raw.headers,
        body: if binary { String::new() } else { String::from_utf8_lossy(&raw.bytes).into_owned() },
        binary,
        truncated: raw.truncated,
        size,
        ms,
    })
}

#[derive(Debug, Serialize, PartialEq)]
pub struct Field {
    pub on: bool,
    pub key: String,
    pub value: String,
}

/// Zeile eines multipart/form-data-Formulars.
#[derive(Debug, Serialize, PartialEq)]
pub struct Part {
    pub on: bool,
    pub key: String,
    /// Bei Dateien leer; die Datei wählt man in der Oberfläche.
    pub value: String,
    pub file: bool,
}

#[derive(Debug, Serialize)]
pub struct Operation {
    pub name: String,
    pub group: String,
    pub method: String,
    /// Beginnt mit {{baseUrl}}; Pfadparameter bleiben als {name} stehen.
    pub url: String,
    pub params: Vec<Field>,
    pub headers: Vec<Field>,
    pub body: String,
    /// Dann wird `form` statt `body` gesendet.
    pub multipart: bool,
    pub form: Vec<Part>,
}

#[derive(Debug, Serialize)]
pub struct Spec {
    pub title: String,
    pub operations: Vec<Operation>,
    /// Variablen, die die Anfragen verwenden, mit ihren Ausgangswerten.
    pub variables: Vec<(String, String)>,
}

/// `source` ist die Adresse der Beschreibung bzw. der Swagger-UI-Seite oder der Inhalt der Beschreibung (JSON oder YAML).
pub fn import(source: &str) -> Result<Spec, String> {
    let source = source.trim();
    if !source.starts_with("http://") && !source.starts_with("https://") {
        return parse_spec(source, "");
    }
    let (url, content) = download(source)?;
    if content.trim_start_matches('\u{feff}').trim_start().starts_with('<') {
        import_page(source, &url, &content)
    } else {
        parse_spec(&content, &url)
    }
}

/// Liefert die Adresse nach allen Weiterleitungen und den Inhalt.
fn download(url: &str) -> Result<(String, String), String> {
    let raw = fetch(&Request { method: "GET".into(), url: url.into(), ..Default::default() }, MAX_SPEC)?;
    if !raw.status.is_success() {
        return Err(msg("err.api_status", &[&raw.status.to_string()]));
    }
    if raw.truncated {
        return Err(msg("err.api_spec_big", &[]));
    }
    Ok((raw.url, String::from_utf8_lossy(&raw.bytes).into_owned()))
}

/// Sucht in einer Swagger-UI-Seite und ihren Startskripten nach der Beschreibung.
/// `asked` ist die eingegebene Adresse, `page` die nach Weiterleitungen.
fn import_page(asked: &str, page: &str, html: &str) -> Result<Spec, String> {
    let not_found = || msg("err.api_spec", &[]);
    let base = Url::parse(page).map_err(|_| not_found())?;
    // Bei mehreren Beschreibungen wählt die Seite über diesen Parameter aus, sonst gilt die erste.
    let primary = Url::parse(asked).ok().and_then(|u| u.query_pairs().find(|(k, _)| k == "urls.primaryName").map(|(_, v)| v.into_owned()));
    let mut text = html.to_owned();
    for src in start_scripts(html) {
        if let Ok((_, script)) = base.join(src).map_err(|_| not_found()).and_then(|u| download(u.as_str())) {
            text.push('\n');
            text.push_str(&script);
        }
    }
    let text: String = text.lines().filter(|l| !l.trim_start().starts_with("//")).collect::<Vec<_>>().join("\n");

    // NestJS und swagger-ui-express betten die Beschreibung in das Skript ein.
    let embedded = after(&text, "swaggerDoc").find_map(|rest| {
        let mut values = serde_json::Deserializer::from_str(rest).into_iter::<Value>();
        values.next()?.ok().filter(Value::is_object)?;
        Some(&rest[..values.byte_offset()])
    });
    if let Some(doc) = embedded {
        return parse_spec(doc, page).map(|spec| on_host_of(spec, page));
    }
    // springdoc nennt eine Konfiguration; die Adresse daneben ist dann nur die Vorgabe von Swagger UI.
    let configured = strings(&text, "configUrl")
        .next()
        .and_then(|c| base.join(&c).ok())
        .and_then(|u| download(u.as_str()).ok())
        .and_then(|(_, config)| spec_link(&config, primary.as_deref()));
    let link = configured.or_else(|| spec_link(&text, primary.as_deref())).ok_or_else(not_found)?;
    let (url, content) = download(base.join(&link).map_err(|_| not_found())?.as_str())?;
    let spec = parse_spec(&content, &url)?;
    // Eine Beschreibung von einem anderen Server gehört nicht zum Server der Seite.
    Ok(if origin(&url) == origin(page) { on_host_of(spec, page) } else { spec })
}

/// Die API läuft dort, wo ihre Swagger-UI-Seite liegt; aus der Beschreibung gilt nur der Pfad.
fn on_host_of(mut spec: Spec, page: &str) -> Spec {
    if let Some((_, url)) = spec.variables.iter_mut().find(|(name, _)| name == "baseUrl") {
        *url = format!("{}{}", origin(page), &url[origin(url).len()..]);
    }
    spec
}

/// Nur die Skripte, die Swagger UI einrichten; das große Bundle bleibt außen vor.
fn start_scripts(html: &str) -> impl Iterator<Item = &str> {
    html.split("<script")
        .skip(1)
        .filter_map(|tag| quoted(tag.split('>').next()?.split_once("src=")?.1))
        .filter(|src| {
            let path = src.split(['?', '#']).next().unwrap_or_default();
            let file = path.rsplit('/').next().unwrap_or_default();
            file.contains("init") || file == "index.js"
        })
}

/// Alles hinter jedem „key:“, in JavaScript wie in JSON.
fn after<'a>(text: &'a str, key: &'a str) -> impl Iterator<Item = &'a str> {
    text.match_indices(key).filter_map(move |(i, _)| {
        if text[..i].chars().next_back().is_some_and(|c| c.is_alphanumeric() || "_.$".contains(c)) {
            return None;
        }
        let rest = text[i + key.len()..].trim_start_matches(['"', '\'']).trim_start();
        Some(rest.strip_prefix(':')?.trim_start())
    })
}

/// Inhalt der Zeichenkette, mit der `text` beginnt.
fn quoted(text: &str) -> Option<&str> {
    let quote = text.chars().next().filter(|c| matches!(c, '"' | '\''))?;
    text[1..].split_once(quote).map(|(value, _)| value)
}

fn strings<'a>(text: &'a str, key: &'a str) -> impl Iterator<Item = String> + 'a {
    after(text, key).filter_map(quoted).filter(|s| !s.is_empty()).map(|s| s.replace("\\/", "/"))
}

/// Adresse aus `url` oder `urls`, bevorzugt die mit dem Namen `primary`.
fn spec_link(text: &str, primary: Option<&str>) -> Option<String> {
    primary
        .and_then(|p| text.split('}').find(|part| strings(part, "name").any(|n| n == p)))
        .and_then(|part| strings(part, "url").next())
        .or_else(|| strings(text, "url").next())
}

fn yaml_to_json(value: serde_norway::Value) -> Value {
    use serde_norway::Value as Yaml;
    match value {
        Yaml::Null => Value::Null,
        Yaml::Bool(b) => b.into(),
        Yaml::Number(n) => n.as_i64().map(Value::from).or_else(|| n.as_u64().map(Value::from)).unwrap_or_else(|| json!(n.as_f64())),
        Yaml::String(s) => s.into(),
        Yaml::Sequence(s) => s.into_iter().map(yaml_to_json).collect(),
        // Schlüssel wie der Statuscode 200 sind in YAML Zahlen.
        Yaml::Mapping(m) => Value::Object(m.into_iter().map(|(k, v)| (text(&yaml_to_json(k)), yaml_to_json(v))).collect()),
        Yaml::Tagged(t) => yaml_to_json(t.value),
    }
}

fn text(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

/// Folgt Verweisen innerhalb der Datei („#/…“).
fn resolve<'a>(root: &'a Value, mut value: &'a Value) -> &'a Value {
    for _ in 0..16 {
        let Some(target) = value["$ref"].as_str().and_then(|r| r.strip_prefix('#')).and_then(|p| root.pointer(p)) else { break };
        value = target;
    }
    value
}

/// Beispielwert zu einem Schema. `budget` begrenzt verschachtelte und sich selbst enthaltende Typen.
fn sample(root: &Value, schema: &Value, depth: u8, budget: &mut u32) -> Value {
    let schema = resolve(root, schema);
    if depth > 6 || *budget == 0 {
        return Value::Null;
    }
    *budget -= 1;
    for key in ["example", "default", "const"] {
        if let Some(v) = schema.get(key) {
            return v.clone();
        }
    }
    if let Some(first) = schema["examples"].get(0).or_else(|| schema["enum"].get(0)) {
        return first.clone();
    }
    if let Some(parts) = schema["allOf"].as_array() {
        let mut all = Map::new();
        for part in parts {
            if let Value::Object(o) = sample(root, part, depth + 1, budget) {
                all.extend(o);
            }
        }
        return all.into();
    }
    if let Some(first) = schema["oneOf"].get(0).or_else(|| schema["anyOf"].get(0)) {
        return sample(root, first, depth + 1, budget);
    }
    // OpenAPI 3.1 erlaubt mehrere Typen, etwa ["string", "null"].
    let kind = schema["type"].as_str().or_else(|| schema["type"].get(0).and_then(Value::as_str));
    match kind {
        Some("integer" | "number") => 0.into(),
        Some("boolean") => true.into(),
        Some("array") => json!([sample(root, &schema["items"], depth + 1, budget)]),
        Some("string") => match schema["format"].as_str() {
            Some("date") => "2026-01-01".into(),
            Some("date-time") => "2026-01-01T00:00:00Z".into(),
            Some("uuid") => "00000000-0000-0000-0000-000000000000".into(),
            _ => "string".into(),
        },
        _ => match schema["properties"].as_object() {
            Some(props) => Value::Object(
                props.iter().filter(|(_, p)| resolve(root, p)["readOnly"] != true).map(|(k, p)| (k.clone(), sample(root, p, depth + 1, budget))).collect(),
            ),
            None => json!({}),
        },
    }
}

/// Schema, Beispiel oder Vorgabe eines Parameters bzw. Inhalts als Beispielwert.
fn example(root: &Value, holder: &Value) -> Value {
    let named = holder["examples"].as_object().and_then(|m| m.values().next()).map(|e| &resolve(root, e)["value"]);
    if let Some(v) = holder.get("example").or(named.filter(|v| !v.is_null())) {
        return v.clone();
    }
    // Swagger 2.0 beschreibt den Typ direkt am Parameter.
    let schema = holder.get("schema").unwrap_or(holder);
    sample(root, schema, 0, &mut 500)
}

fn pretty(value: &Value) -> String {
    value.as_str().map_or_else(|| serde_json::to_string_pretty(value).unwrap_or_default(), str::to_owned)
}

fn is_file(root: &Value, schema: &Value) -> bool {
    let schema = resolve(root, schema);
    // Swagger 2.0 kennt type: file, OpenAPI 3.0 format: binary, 3.1 contentMediaType.
    schema["type"] == "file"
        || schema["format"] == "binary"
        || (schema["contentMediaType"].is_string() && schema["contentEncoding"].is_null())
        || schema.get("items").is_some_and(|i| resolve(root, i)["format"] == "binary")
}

/// Felder eines multipart-Schemas, auch aus den Teilen eines allOf.
fn parts(root: &Value, schema: &Value) -> Vec<Part> {
    let schema = resolve(root, schema);
    let mut out = Vec::new();
    for s in std::iter::once(schema).chain(schema["allOf"].as_array().into_iter().flatten().map(|s| resolve(root, s))) {
        for (key, p) in s["properties"].as_object().into_iter().flatten() {
            if resolve(root, p)["readOnly"] == true {
                continue;
            }
            let on = s["required"].as_array().is_some_and(|r| r.iter().any(|n| n == key.as_str()));
            let file = is_file(root, p);
            let value = if file { String::new() } else { text(&sample(root, p, 0, &mut 500)) };
            out.push(Part { on, key: key.clone(), value, file });
        }
    }
    out
}

fn encode_form(fields: &[(String, String)]) -> String {
    let enc = |s: &str| -> String {
        s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-._~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
    };
    fields.iter().map(|(k, v)| format!("{}={}", enc(k), enc(v))).collect::<Vec<_>>().join("&")
}

/// "https://host:1/a/b" → "https://host:1"
fn origin(url: &str) -> &str {
    let start = url.find("://").map_or(url.len(), |i| i + 3);
    let end = url[start..].find(['/', '?', '#']).map_or(url.len(), |i| start + i);
    &url[..end]
}

fn base_url(doc: &Value, source: &str) -> String {
    let url = if doc["swagger"].is_string() {
        let scheme = doc["schemes"][0].as_str().or_else(|| source.split_once("://").map(|s| s.0)).unwrap_or("http");
        let host = doc["host"].as_str().or_else(|| origin(source).split_once("://").map(|s| s.1)).unwrap_or("localhost");
        format!("{scheme}://{host}{}", doc["basePath"].as_str().unwrap_or_default())
    } else {
        let server = &doc["servers"][0];
        let mut url = server["url"].as_str().unwrap_or_default().to_owned();
        for (name, var) in server["variables"].as_object().into_iter().flatten() {
            url = url.replace(&format!("{{{name}}}"), &text(&var["default"]));
        }
        if !url.contains("://") {
            let host = if source.is_empty() { "http://localhost" } else { origin(source) };
            url = format!("{host}/{}", url.trim_start_matches(['.', '/']));
        }
        url
    };
    url.trim_end_matches('/').to_owned()
}

/// Kopfzeilen für die Anmeldung. Die Werte stehen in Variablen.
fn auth_headers(doc: &Value, op: &Value) -> Vec<Field> {
    let schemes = doc.pointer("/components/securitySchemes").unwrap_or(&doc["securityDefinitions"]);
    let required = op.get("security").unwrap_or(&doc["security"]);
    let mut out: Vec<Field> = Vec::new();
    for name in required.as_array().into_iter().flatten().filter_map(Value::as_object).flat_map(Map::keys) {
        let s = resolve(doc, &schemes[name]);
        let (key, value) = match s["type"].as_str() {
            Some("apiKey") if s["in"] == "header" => (text(&s["name"]), format!("{{{{{name}}}}}")),
            Some("basic") => ("Authorization".into(), "Basic {{basic}}".into()),
            Some("http") if s["scheme"].as_str().is_some_and(|x| x.eq_ignore_ascii_case("basic")) => ("Authorization".into(), "Basic {{basic}}".into()),
            Some("http" | "oauth2" | "openIdConnect") => ("Authorization".into(), "Bearer {{token}}".into()),
            _ => continue,
        };
        if !out.iter().any(|f| f.key == key) {
            out.push(Field { on: true, key, value });
        }
    }
    out
}

fn operation(doc: &Value, path: &str, method: &str, item: &Value, op: &Value) -> Operation {
    let mut url = format!("{{{{baseUrl}}}}{path}");
    let mut params = Vec::new();
    let mut headers = auth_headers(doc, op);
    let mut body = String::new();
    let mut content_type = None;
    let mut fields: Vec<Part> = Vec::new();
    let consumes = op.get("consumes").unwrap_or(&doc["consumes"]);
    let mut multipart = false;

    // Angaben an der Operation ersetzen gleichnamige am Pfad.
    let mut list: Vec<&Value> = Vec::new();
    for p in [item, op].iter().flat_map(|x| x["parameters"].as_array().into_iter().flatten()) {
        let p = resolve(doc, p);
        list.retain(|q| q["name"] != p["name"] || q["in"] != p["in"]);
        list.push(p);
    }
    for p in list {
        let key = text(&p["name"]);
        let required = p["required"] == true;
        let value = || text(&example(doc, p));
        match p["in"].as_str() {
            // Nur vorgegebene Werte einsetzen, sonst bleibt {name} zum Ausfüllen stehen.
            Some("path") => {
                let given = ["example", "default"].iter().find_map(|k| p.get(*k).or_else(|| p["schema"].get(*k)));
                if let Some(v) = given {
                    url = url.replace(&format!("{{{key}}}"), &text(v));
                }
            }
            Some("query") => params.push(Field { on: required, value: value(), key }),
            Some("header") => headers.push(Field { on: required, value: value(), key }),
            Some("body") => {
                body = pretty(&example(doc, p));
                content_type = Some("application/json".to_owned());
            }
            Some("formData") => {
                let file = p["type"] == "file";
                fields.push(Part { on: required, value: if file { String::new() } else { value() }, key, file });
            }
            _ => {}
        }
    }
    if fields.iter().any(|f| f.file) || (!fields.is_empty() && consumes.as_array().is_some_and(|c| c.iter().any(|t| t == "multipart/form-data"))) {
        multipart = true;
    } else if !fields.is_empty() {
        let pairs: Vec<_> = fields.drain(..).map(|f| (f.key, f.value)).collect();
        body = encode_form(&pairs);
        content_type = Some("application/x-www-form-urlencoded".into());
    }

    if let Some(content) = resolve(doc, &op["requestBody"])["content"].as_object() {
        let chosen = content.iter().find(|(t, _)| t.contains("json")).or_else(|| content.iter().next());
        if let Some((kind, media)) = chosen {
            let value = example(doc, media);
            if kind.starts_with("multipart/form-data") {
                multipart = true;
                fields = parts(doc, &media["schema"]);
            } else if kind.contains("x-www-form-urlencoded") {
                let fields: Vec<_> = value.as_object().into_iter().flatten().map(|(k, v)| (k.clone(), text(v))).collect();
                body = encode_form(&fields);
                content_type = Some(kind.clone());
            } else if !kind.starts_with("multipart/") {
                body = pretty(&value);
                content_type = Some(kind.clone());
            }
        }
    }
    if let Some(value) = content_type {
        headers.push(Field { on: true, key: "Content-Type".into(), value });
    }

    let name = ["summary", "operationId"].iter().find_map(|k| op[*k].as_str().filter(|s| !s.is_empty()));
    Operation {
        name: name.map_or_else(|| path.to_owned(), str::to_owned),
        group: op["tags"][0].as_str().unwrap_or_default().to_owned(),
        method: method.to_uppercase(),
        url,
        params,
        headers,
        body,
        multipart,
        form: fields,
    }
}

/// `source` ist die Adresse, von der die Beschreibung stammt, oder leer.
pub fn parse_spec(content: &str, source: &str) -> Result<Spec, String> {
    let content = content.trim_start_matches('\u{feff}');
    let doc = serde_json::from_str::<Value>(content)
        .ok()
        .or_else(|| serde_norway::from_str(content).ok().map(yaml_to_json))
        .filter(|d| d["openapi"].is_string() || !d["swagger"].is_null())
        .ok_or_else(|| msg("err.api_spec", &[]))?;
    let mut operations = Vec::new();
    for (path, item) in doc["paths"].as_object().into_iter().flatten() {
        let item = resolve(&doc, item);
        for method in METHODS {
            if let Some(op) = item.get(method) {
                operations.push(operation(&doc, path, method, item, op));
            }
        }
    }
    if operations.is_empty() {
        return Err(msg("err.api_spec_empty", &[]));
    }
    let mut variables = vec![("baseUrl".to_owned(), base_url(&doc, source))];
    for header in operations.iter().flat_map(|o| &o.headers) {
        let Some(name) = header.value.split_once("{{").and_then(|(_, rest)| rest.strip_suffix("}}")) else { continue };
        if !variables.iter().any(|(n, _)| n == name) {
            variables.push((name.to_owned(), String::new()));
        }
    }
    Ok(Spec { title: text(&doc["info"]["title"]), operations, variables })
}
