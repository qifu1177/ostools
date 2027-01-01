//! Passwörter (auch gemerkte zu Datenbankverbindungen), Werte der API-Variablen sowie geheimer Header, Parameter und Formularfelder stehen verschlüsselt in zustand.json; der Schlüssel liegt im System-Schlüsselbund.
//! Mit Master-Passwort liegen die Einträge der Passwortverwaltung stattdessen in einem eigenen Tresor.
use aes_gcm::aead::{Aead, AeadCore, KeyInit, OsRng};
use aes_gcm::{Aes256Gcm, Nonce};
use argon2::password_hash::{PasswordHash, PasswordVerifier, SaltString};
use argon2::Argon2;
use serde_json::{Map, Value};
use std::path::Path;
use std::sync::OnceLock;

pub type Key = [u8; 32];
const PREFIX: &str = "enc:v1:";

/// Holt oder erzeugt den Schlüssel. Nur ein Versuch je Programmlauf, damit eine Ablehnung nicht ständig neu fragt.
pub fn keychain_key() -> Option<Key> {
    static KEY: OnceLock<Option<Key>> = OnceLock::new();
    *KEY.get_or_init(|| {
        let entry = keyring::Entry::new("Hafenmeister", "zustand.json").ok()?;
        match entry.get_secret() {
            Ok(secret) => secret.try_into().ok(),
            Err(keyring::Error::NoEntry) => {
                let key: Key = Aes256Gcm::generate_key(OsRng).into();
                entry.set_secret(&key).ok()?;
                Some(key)
            }
            Err(_) => None,
        }
    })
}

fn encrypt(key: &Key, plain: &str) -> Option<String> {
    let nonce = Aes256Gcm::generate_nonce(&mut OsRng);
    let data = Aes256Gcm::new(key.into()).encrypt(&nonce, plain.as_bytes()).ok()?;
    Some(nonce.iter().chain(&data).fold(PREFIX.to_owned(), |out, b| out + &format!("{b:02x}")))
}

fn decrypt(key: &Key, stored: &str) -> Option<String> {
    let hex = stored.strip_prefix(PREFIX)?;
    let bytes: Vec<u8> = (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(hex.get(i..i + 2)?, 16).ok()).collect::<Option<_>>()?;
    let (nonce, data) = bytes.split_at_checked(12)?;
    String::from_utf8(Aes256Gcm::new(key.into()).decrypt(Nonce::from_slice(nonce), data).ok()?).ok()
}

/// Listen unter /api mit geheimen Zeilen.
const PLACES: [(&str, &str); 4] = [("envs", "vars"), ("items", "headers"), ("items", "params"), ("items", "form")];

/// Einträge der Passwortverwaltung: `value` ist immer geheim, `key` die ID des Eintrags.
const PASSWORDS: (&str, &str) = ("passwords", "items");

/// Verlauf der PostgreSQL-Verbindungen: `value` ist das gemerkte Passwort, `key` die Verbindung.
const CONNECTIONS: (&str, &str) = ("postgres", "history");

/// Ruft `f` für jedes Passwort, jede Variable und jeden geheimen Header, Parameter oder jedes geheime Formularfeld auf, mit Liste, ID des Besitzers und Zeilennummer.
fn each_secret(state: &mut Value, mut f: impl FnMut((&str, &str), &Value, usize, &mut Map<String, Value>)) {
    for list in [PASSWORDS, CONNECTIONS] {
        let Some(rows) = state.pointer_mut(&format!("/{}/{}", list.0, list.1)).and_then(Value::as_array_mut) else { continue };
        for (i, row) in rows.iter_mut().enumerate() {
            if let Some(row) = row.as_object_mut() {
                f(list, &Value::Null, i, row);
            }
        }
    }
    for place in PLACES {
        let Some(owners) = state.pointer_mut(&format!("/api/{}", place.0)).and_then(Value::as_array_mut) else { continue };
        for owner in owners {
            let id = owner["id"].clone();
            for (i, row) in owner.get_mut(place.1).and_then(Value::as_array_mut).into_iter().flatten().enumerate() {
                let Some(row) = row.as_object_mut() else { continue };
                // Bei Dateizeilen steht als Wert nur der Dateiname.
                if row.get("file").and_then(Value::as_bool) == Some(true) { continue }
                let name = row.get("key").and_then(Value::as_str).unwrap_or_default().trim();
                let lower = name.to_ascii_lowercase();
                if place.1 == "vars" || ["authorization", "cookie", "token", "key", "secret", "password"].iter().any(|part| lower.contains(part)) {
                    f(place, &id, i, row);
                }
            }
        }
    }
}

/// Nur Verweise auf Variablen, höchstens mit dem Verfahren davor („Bearer {{token}}“)?
fn only_references(value: &str) -> bool {
    let mut rest = value;
    let mut text = String::new();
    while let Some((before, (_, after))) = rest.split_once("{{").and_then(|(before, more)| Some((before, more.split_once("}}")?))) {
        text = text + before + " ";
        rest = after;
    }
    text += rest;
    text.split_whitespace().all(|word| ["bearer", "basic", "token", "apikey"].iter().any(|s| word.eq_ignore_ascii_case(s)))
}

/// Bisher gespeicherter Wert der Zeile, bevorzugt an derselben Stelle.
fn previous(old: &Value, place: (&str, &str), owner: &Value, i: usize, name: Option<&Value>) -> Value {
    let rows = if place == PASSWORDS || place == CONNECTIONS {
        old.pointer(&format!("/{}/{}", place.0, place.1)).and_then(Value::as_array)
    } else {
        let owners = old.pointer(&format!("/api/{}", place.0)).and_then(Value::as_array);
        owners.into_iter().flatten().find(|o| &o["id"] == owner).and_then(|o| o[place.1].as_array())
    };
    rows.and_then(|rows| rows.get(i).filter(|r| r.get("key") == name).or_else(|| rows.iter().find(|r| r.get("key") == name)))
        .and_then(|r| r.get("value"))
        .cloned()
        .unwrap_or_else(|| "".into())
}

/// Verschlüsselt vor dem Speichern. Ohne Schlüssel kommt kein neuer Klartext auf die Platte: Dort bleibt, was in
/// `old` (dem bisherigen Inhalt) stand, und das Ergebnis ist false.
pub fn seal(state: &mut Value, old: &Value, key: impl Fn() -> Option<Key>) -> bool {
    let mut complete = true;
    each_secret(state, |place, owner, i, row| {
        // Beim Laden nicht entschlüsselbar gewesen und seither nicht neu eingetragen
        let sealed = row.remove("sealed");
        let value = row.get("value").and_then(Value::as_str).unwrap_or_default();
        let stored = if value.is_empty() {
            sealed
        } else if place != PASSWORDS && place != CONNECTIONS && place.1 != "vars" && only_references(value) {
            None
        } else {
            Some(key().and_then(|k| encrypt(&k, value)).map(Value::from).unwrap_or_else(|| {
                complete = false;
                previous(old, place, owner, i, row.get("key"))
            }))
        };
        if let Some(stored) = stored {
            row.insert("value".into(), stored);
        }
    });
    complete
}

/// Entschlüsselt nach dem Laden. Was sich nicht öffnen lässt, wandert nach `sealed` und bleibt so erhalten.
/// Klartext aus früheren Versionen bleibt stehen und wird beim nächsten Speichern verschlüsselt.
pub fn open(state: &mut Value, key: impl Fn() -> Option<Key>) {
    each_secret(state, |_, _, _, row| {
        let Some(stored) = row.get("value").and_then(Value::as_str).filter(|v| v.starts_with(PREFIX)).map(str::to_owned) else { return };
        let plain = key().and_then(|k| decrypt(&k, &stored));
        if plain.is_none() {
            row.insert("sealed".into(), stored.into());
        }
        row.insert("value".into(), plain.unwrap_or_default().into());
    });
}

// Master-Passwort: Ist eines gesetzt, liegen die Einträge der Passwortverwaltung vollständig verschlüsselt in
// tresor.json statt in zustand.json. Der Schlüssel wird mit Argon2id aus dem Passwort abgeleitet und nie gespeichert.
// Alle Funktionen erwarten den App-Datenordner; Aufrufe dürfen sich nicht überschneiden.
const STATE: &str = "zustand.json";
const VAULT: &str = "tresor.json";
/// Argon2-Hash der früheren Zugangssperre; wird beim ersten Entsperren durch den Tresor ersetzt.
const ACCESS: &str = "zugang.hash";

/// Schlüssel des entsperrten Tresors. Lebt nur im Arbeitsspeicher.
pub struct Vault {
    key: Key,
    salt: String,
}

fn exists(file: &Path) -> Result<bool, String> {
    file.try_exists().map_err(|e| e.to_string())
}

pub fn is_protected(dir: &Path) -> Result<bool, String> {
    Ok(exists(&dir.join(VAULT))? || exists(&dir.join(ACCESS))?)
}

/// Schreibt erst daneben und benennt dann um, damit ein Abbruch keine halbe Datei hinterlässt.
fn replace(file: &Path, content: &str) -> Result<(), String> {
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let part = file.with_extension("tmp");
    std::fs::write(&part, content).and_then(|()| std::fs::rename(&part, file)).map_err(|e| e.to_string())
}

/// Null, wenn es noch keine Datei gibt. Eine unlesbare Datei ist ein Fehler.
fn read_state(dir: &Path) -> Result<Value, String> {
    let file = dir.join(STATE);
    if !exists(&file)? {
        return Ok(Value::Null);
    }
    serde_json::from_slice(&std::fs::read(file).map_err(|e| e.to_string())?).map_err(|e| e.to_string())
}

fn entries(state: &Value) -> Value {
    state.pointer("/passwords/items").cloned().unwrap_or_else(|| Value::Array(Vec::new()))
}

fn drop_entries(state: &mut Value) {
    if let Some(passwords) = state.get_mut("passwords").and_then(Value::as_object_mut) {
        passwords.remove("items");
    }
}

fn put_entries(state: &mut Value, items: Value) {
    if !state.is_object() {
        *state = Value::Object(Map::new());
    }
    if !state["passwords"].is_object() {
        state["passwords"] = Value::Object(Map::new());
    }
    state["passwords"]["items"] = items;
}

pub fn load_state(dir: &Path, key: impl Fn() -> Option<Key>) -> Result<Option<Value>, String> {
    let Ok(mut state) = read_state(dir) else { return Ok(None) };
    if exists(&dir.join(VAULT))? {
        drop_entries(&mut state);
    }
    open(&mut state, key);
    Ok((!state.is_null()).then_some(state))
}

/// Speichert den Zustand der Oberfläche. Mit Tresor landen nie Einträge in zustand.json; ohne Tresor bleiben die
/// gespeicherten erhalten, wenn die Oberfläche keine mitschickt. Das Ergebnis ist das von `seal`.
pub fn save_state(dir: &Path, mut state: Value, key: impl Fn() -> Option<Key>) -> Result<bool, String> {
    let old = read_state(dir).unwrap_or_default();
    let vaulted = exists(&dir.join(VAULT))?;
    if vaulted {
        drop_entries(&mut state);
    }
    let missing = state.pointer("/passwords/items").is_none();
    let complete = seal(&mut state, &old, key);
    if !vaulted && missing {
        if let Some(items) = old.pointer("/passwords/items") {
            put_entries(&mut state, items.clone());
        }
    }
    replace(&dir.join(STATE), &state.to_string())?;
    Ok(complete)
}

fn derive(password: &str, salt: &str) -> Result<Key, String> {
    let mut key = Key::default();
    Argon2::default().hash_password_into(password.as_bytes(), salt.as_bytes(), &mut key).map_err(|e| e.to_string())?;
    Ok(key)
}

fn new_vault(password: &str) -> Result<Vault, String> {
    let salt = SaltString::generate(&mut OsRng).as_str().to_owned();
    Ok(Vault { key: derive(password, &salt)?, salt })
}

fn write_vault(dir: &Path, vault: &Vault, items: &Value) -> Result<(), String> {
    let data = encrypt(&vault.key, &items.to_string()).ok_or_else(|| crate::msg("err.vault", &[]))?;
    replace(&dir.join(VAULT), &serde_json::json!({"salt": vault.salt, "data": data}).to_string())
}

fn open_vault(dir: &Path, password: &str) -> Result<(Vault, Value), String> {
    let damaged = || crate::msg("err.vault", &[]);
    let stored: Value = serde_json::from_slice(&std::fs::read(dir.join(VAULT)).map_err(|e| e.to_string())?).map_err(|_| damaged())?;
    let (salt, data) = stored["salt"].as_str().zip(stored["data"].as_str()).ok_or_else(damaged)?;
    let vault = Vault { key: derive(password, salt)?, salt: salt.to_owned() };
    let plain = decrypt(&vault.key, data).ok_or_else(|| crate::msg("err.access_wrong", &[]))?;
    Ok((vault, serde_json::from_str(&plain).map_err(|_| damaged())?))
}

/// Prüft das Passwort gegen die frühere Zugangssperre.
fn check_access(dir: &Path, password: &str) -> Result<(), String> {
    let stored = std::fs::read_to_string(dir.join(ACCESS)).map_err(|e| e.to_string())?;
    let hash = PasswordHash::new(stored.trim()).map_err(|e| e.to_string())?;
    Argon2::default().verify_password(password.as_bytes(), &hash).map_err(|_| crate::msg("err.access_wrong", &[]))
}

fn drop_access(dir: &Path) -> Result<(), String> {
    let file = dir.join(ACCESS);
    if exists(&file)? {
        std::fs::remove_file(file).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Die bisher mit dem Schlüsselbund verschlüsselten Einträge im Klartext.
fn keychain_entries(dir: &Path, key: impl Fn() -> Option<Key>) -> Result<Value, String> {
    let mut state = read_state(dir)?;
    open(&mut state, key);
    Ok(entries(&state))
}

/// Verschiebt die Einträge aus zustand.json in einen neuen Tresor. Lässt sich einer nicht entschlüsseln, bleibt alles, wie es ist.
fn create_vault(dir: &Path, password: &str, key: impl Fn() -> Option<Key>) -> Result<(Vault, Value), String> {
    let items = keychain_entries(dir, key)?;
    if items.as_array().into_iter().flatten().any(|row| row.get("sealed").is_some()) {
        return Err(crate::msg("err.access_sealed", &[]));
    }
    let vault = new_vault(password)?;
    write_vault(dir, &vault, &items)?;
    let mut state = read_state(dir)?;
    if !state.is_null() {
        drop_entries(&mut state);
        replace(&dir.join(STATE), &state.to_string())?;
    }
    drop_access(dir)?;
    Ok((vault, items))
}

/// Öffnet den Tresor und liefert die Einträge im Klartext.
pub fn unlock(dir: &Path, password: &str, key: impl Fn() -> Option<Key>) -> Result<(Vault, Value), String> {
    if exists(&dir.join(VAULT))? {
        return open_vault(dir, password);
    }
    check_access(dir, password)?;
    create_vault(dir, password, key)
}

pub fn save_entries(dir: &Path, vault: &Vault, items: &Value) -> Result<(), String> {
    if !exists(&dir.join(VAULT))? {
        return Err(crate::msg("err.access_locked", &[]));
    }
    write_vault(dir, vault, items)
}

/// Setzt oder ändert das Master-Passwort. Gibt es schon eines, muss `current` dazu passen.
pub fn set_password(dir: &Path, current: &str, password: &str, key: impl Fn() -> Option<Key>) -> Result<(), String> {
    if password.is_empty() {
        return Err(crate::msg("err.access_empty", &[]));
    }
    if exists(&dir.join(VAULT))? {
        let (_, items) = open_vault(dir, current)?;
        write_vault(dir, &new_vault(password)?, &items)?;
        return drop_access(dir);
    }
    if exists(&dir.join(ACCESS))? {
        check_access(dir, current)?;
    }
    create_vault(dir, password, key).map(drop)
}

/// Entfernt das Master-Passwort: Die Einträge liegen danach wieder mit dem Schlüsselbund verschlüsselt in
/// zustand.json. Liefert sie im Klartext.
pub fn remove_password(dir: &Path, current: &str, key: impl Fn() -> Option<Key>) -> Result<Value, String> {
    if !exists(&dir.join(VAULT))? {
        check_access(dir, current)?;
        let items = keychain_entries(dir, key)?;
        drop_access(dir)?;
        return Ok(items);
    }
    let (_, items) = open_vault(dir, current)?;
    let mut sealed = serde_json::json!({"passwords": {"items": items.clone()}});
    if !seal(&mut sealed, &Value::Null, key) {
        return Err(crate::msg("err.keychain", &[]));
    }
    let mut state = read_state(dir)?;
    put_entries(&mut state, entries(&sealed));
    replace(&dir.join(STATE), &state.to_string())?;
    drop_access(dir)?;
    std::fs::remove_file(dir.join(VAULT)).map_err(|e| e.to_string())?;
    Ok(items)
}
