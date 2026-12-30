//! Werte der API-Variablen (Tokens) stehen verschlüsselt in zustand.json; der Schlüssel liegt im System-Schlüsselbund.
use aes_gcm::aead::{Aead, AeadCore, KeyInit, OsRng};
use aes_gcm::{Aes256Gcm, Nonce};
use serde_json::{Map, Value};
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

/// Ruft `f` mit der Umgebungs-ID und jeder Variablenzeile auf.
fn each_var(state: &mut Value, mut f: impl FnMut(&Value, &mut Map<String, Value>)) {
    let Some(envs) = state.pointer_mut("/api/envs").and_then(Value::as_array_mut) else { return };
    for env in envs {
        let id = env["id"].clone();
        for row in env.get_mut("vars").and_then(Value::as_array_mut).into_iter().flatten() {
            if let Some(row) = row.as_object_mut() {
                f(&id, row);
            }
        }
    }
}

fn previous(old: &Value, env: &Value, name: Option<&Value>) -> Value {
    let envs = old.pointer("/api/envs").and_then(Value::as_array);
    let vars = envs.into_iter().flatten().find(|e| &e["id"] == env).and_then(|e| e["vars"].as_array());
    vars.into_iter().flatten().find(|v| v.get("key") == name).and_then(|v| v.get("value")).cloned().unwrap_or_else(|| "".into())
}

/// Verschlüsselt vor dem Speichern. Ohne Schlüssel kommt kein neuer Klartext auf die Platte: Dort bleibt, was in
/// `old` (dem bisherigen Inhalt) stand, und das Ergebnis ist false.
pub fn seal(state: &mut Value, old: &Value, key: impl Fn() -> Option<Key>) -> bool {
    let mut complete = true;
    each_var(state, |env, row| {
        // Beim Laden nicht entschlüsselbar gewesen und seither nicht neu eingetragen
        let sealed = row.remove("sealed");
        let value = row.get("value").and_then(Value::as_str).unwrap_or_default();
        let stored = if value.is_empty() {
            sealed
        } else {
            Some(key().and_then(|k| encrypt(&k, value)).map(Value::from).unwrap_or_else(|| {
                complete = false;
                previous(old, env, row.get("key"))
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
    each_var(state, |_, row| {
        let Some(stored) = row.get("value").and_then(Value::as_str).filter(|v| v.starts_with(PREFIX)).map(str::to_owned) else { return };
        let plain = key().and_then(|k| decrypt(&k, &stored));
        if plain.is_none() {
            row.insert("sealed".into(), stored.into());
        }
        row.insert("value".into(), plain.unwrap_or_default().into());
    });
}
