pub mod api;
pub mod archive;
pub mod browser;
pub mod docx;
pub mod docx_edit;
pub mod files;
pub mod git;
mod patch;
pub mod net;
pub mod preview;
pub mod secrets;
pub mod term;
pub mod xlsx;
pub mod xlsx_edit;

/// Sprachneutrale Meldung: Schlüssel und Werte, durch U+001F getrennt. Übersetzt wird in ui/i18n.js.
pub fn msg(code: &str, args: &[&str]) -> String {
    std::iter::once(code).chain(args.iter().copied()).collect::<Vec<_>>().join("\u{1f}")
}
