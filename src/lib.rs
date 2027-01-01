pub mod api;
pub mod archive;
pub mod browser;
pub mod docx;
pub mod docx_edit;
pub mod files;
pub mod git;
mod patch;
pub mod net;
pub mod postgres;
pub mod pptx;
pub mod pptx_chart;
pub mod pptx_style;
pub mod preview;
pub mod secrets;
pub mod sqlite;
pub mod term;
pub mod xlsx;
pub mod xlsx_edit;

thread_local!(static FORCED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) });

/// Führt `run` ohne Größengrenzen der Vorschau aus, wenn `force` gesetzt ist (der Nutzer hat zugestimmt).
pub fn forced<T>(force: bool, run: impl FnOnce() -> T) -> T {
    // Auch nach einem Abbruch zurücksetzen: Der Thread wird wiederverwendet.
    struct Reset(bool);
    impl Drop for Reset {
        fn drop(&mut self) {
            FORCED.set(self.0);
        }
    }
    let _reset = Reset(FORCED.replace(force));
    run()
}

pub(crate) fn limit(max: u64) -> u64 {
    if FORCED.get() { u64::MAX } else { max }
}

pub(crate) fn node_limit(max: u32) -> u32 {
    if FORCED.get() { u32::MAX } else { max }
}

/// Sprachneutrale Meldung: Schlüssel und Werte, durch U+001F getrennt. Übersetzt wird in ui/i18n.js.
pub fn msg(code: &str, args: &[&str]) -> String {
    std::iter::once(code).chain(args.iter().copied()).collect::<Vec<_>>().join("\u{1f}")
}
