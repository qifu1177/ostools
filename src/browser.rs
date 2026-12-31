//! Web-Browser: Adresszeile deuten und festlegen, was der Browser-Rahmen laden darf.
use crate::msg;
use url::Url;

const SEARCH: &str = "https://duckduckgo.com/";

/// Fremde Seiten dürfen nie auf die Protokolle der App gelangen: Dort gelten sie als lokal und dürften Befehle aufrufen.
/// Unter Windows liegen diese Protokolle unter `http://<name>.localhost`.
pub fn allowed(url: &Url) -> bool {
    match url.scheme() {
        "http" | "https" => url.host_str().is_some_and(|host| !host.trim_end_matches('.').ends_with(".localhost")),
        "about" | "data" | "blob" => true,
        _ => false,
    }
}

/// Vollständige Adresse, Rechnername ohne Schema oder sonst eine Suche.
pub fn address(input: &str) -> Result<Url, String> {
    let input = input.trim();
    let invalid = || msg("err.browser_address", &[input]);
    let url = if input.contains("://") {
        Url::parse(input).map_err(|_| invalid())?
    } else {
        let host = input.split(['/', '?', '#']).next().unwrap_or_default();
        let (name, port) = match host.rsplit_once(':') {
            Some((name, port)) if port.parse::<u16>().is_ok() => (name, true),
            _ => (host, false),
        };
        let local = matches!(name, "localhost" | "127.0.0.1" | "[::1]");
        if !input.contains(char::is_whitespace) && (local || port || name.contains('.')) {
            Url::parse(&format!("{}://{input}", if local { "http" } else { "https" })).map_err(|_| invalid())?
        } else if input.is_empty() {
            return Err(invalid());
        } else {
            Url::parse_with_params(SEARCH, [("q", input)]).map_err(|_| invalid())?
        }
    };
    if matches!(url.scheme(), "http" | "https") && allowed(&url) { Ok(url) } else { Err(invalid()) }
}
