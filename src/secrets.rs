//! Passwörter, Werte der API-Variablen sowie geheimer Header, Parameter und Formularfelder stehen verschlüsselt in zustand.json; der Schlüssel liegt im System-Schlüsselbund.
use aes_gcm::aead::{Aead, AeadCore, KeyInit, OsRng};
use aes_gcm::{Aes256Gcm, Nonce};
use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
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

/// Ruft `f` für jedes Passwort, jede Variable und jeden geheimen Header, Parameter oder jedes geheime Formularfeld auf, mit Liste, ID des Besitzers und Zeilennummer.
fn each_secret(state: &mut Value, mut f: impl FnMut((&str, &str), &Value, usize, &mut Map<String, Value>)) {
    if let Some(rows) = state.pointer_mut("/passwords/items").and_then(Value::as_array_mut) {
        for (i, row) in rows.iter_mut().enumerate() {
            if let Some(row) = row.as_object_mut() {
                f(PASSWORDS, &Value::Null, i, row);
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
    let rows = if place == PASSWORDS {
        old.pointer("/passwords/items").and_then(Value::as_array)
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
        } else if place != PASSWORDS && place.1 != "vars" && only_references(value) {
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

/// Passt `password` zum Zugangspasswort der Passwortverwaltung? In `file` steht nur dessen gesalzener Argon2-Hash.
pub fn access_matches(file: &Path, password: &str) -> Result<bool, String> {
    let stored = std::fs::read_to_string(file).map_err(|e| e.to_string())?;
    let hash = PasswordHash::new(stored.trim()).map_err(|e| e.to_string())?;
    Ok(Argon2::default().verify_password(password.as_bytes(), &hash).is_ok())
}

/// Hebt die Sperre auf. `current` muss zum gesetzten Passwort passen.
pub fn remove_access(file: &Path, current: &str) -> Result<(), String> {
    if !access_matches(file, current)? {
        return Err(crate::msg("err.access_wrong", &[]));
    }
    std::fs::remove_file(file).map_err(|e| e.to_string())
}

/// Setzt oder ändert das Zugangspasswort. Gibt es schon eines, muss `current` dazu passen.
pub fn set_access(file: &Path, current: &str, password: &str) -> Result<(), String> {
    if password.is_empty() {
        return Err(crate::msg("err.access_empty", &[]));
    }
    if file.try_exists().map_err(|e| e.to_string())? && !access_matches(file, current)? {
        return Err(crate::msg("err.access_wrong", &[]));
    }
    let salt = SaltString::generate(&mut OsRng);
    let hash = Argon2::default().hash_password(password.as_bytes(), &salt).map_err(|e| e.to_string())?.to_string();
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    std::fs::write(file, hash).map_err(|e| e.to_string())
}
