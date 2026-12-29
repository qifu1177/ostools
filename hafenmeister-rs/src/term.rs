//! Interaktive Shell in einem Pseudoterminal.
use crate::msg;
use portable_pty::{native_pty_system, ChildKiller, CommandBuilder, MasterPty, PtySize};
use std::io::{Read, Write};
use std::path::Path;
use std::sync::mpsc;

/// Eine laufende Shell. Wird die Sitzung verworfen, endet auch die Shell.
pub struct Session {
    master: Box<dyn MasterPty + Send>,
    input: mpsc::Sender<Vec<u8>>,
    killer: Box<dyn ChildKiller + Send + Sync>,
}

fn fail(e: impl std::fmt::Display) -> String {
    msg("err.term", &[&e.to_string()])
}

fn size(cols: u16, rows: u16) -> PtySize {
    PtySize { rows: rows.max(1), cols: cols.max(1), pixel_width: 0, pixel_height: 0 }
}

impl Session {
    /// Startet die Shell des Benutzers im Ordner `dir`. `on_exit` folgt auf die letzte Ausgabe.
    pub fn open(
        dir: &str,
        cols: u16,
        rows: u16,
        on_data: impl Fn(&[u8]) + Send + 'static,
        on_exit: impl FnOnce() + Send + 'static,
    ) -> Result<Self, String> {
        // portable-pty wiche bei einem fehlenden Ordner stillschweigend ins Benutzerverzeichnis aus.
        if !Path::new(dir).is_absolute() || !Path::new(dir).is_dir() {
            return Err(msg("err.term_dir", &[dir]));
        }
        let pair = native_pty_system().openpty(size(cols, rows)).map_err(fail)?;
        let mut cmd = CommandBuilder::new_default_prog();
        cmd.cwd(dir);
        cmd.env("TERM", "xterm-256color");
        // Aus dem Finder gestartet fehlt die Sprachumgebung; Umlaute kämen sonst zerlegt an.
        #[cfg(target_os = "macos")]
        if ["LC_ALL", "LC_CTYPE", "LANG"].iter().all(|k| std::env::var_os(k).is_none()) {
            cmd.env("LC_CTYPE", "UTF-8");
        }
        let mut reader = pair.master.try_clone_reader().map_err(fail)?;
        let mut writer = pair.master.take_writer().map_err(fail)?;
        let mut child = pair.slave.spawn_command(cmd).map_err(fail)?;
        drop(pair.slave);
        let killer = child.clone_killer();

        std::thread::spawn(move || {
            let mut buf = [0; 8192];
            loop {
                match reader.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => on_data(&buf[..n]),
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                    Err(_) => break,
                }
            }
            let _ = child.wait();
            on_exit();
        });
        // Eigener Faden: Liest die Shell nicht, blockiert großes Einfügen sonst die Oberfläche.
        let (input, rx) = mpsc::channel::<Vec<u8>>();
        std::thread::spawn(move || {
            for data in rx {
                if writer.write_all(&data).is_err() {
                    break;
                }
            }
        });
        Ok(Session { master: pair.master, input, killer })
    }

    pub fn write(&self, data: &str) {
        // Nach dem Ende der Shell geht die Eingabe ins Leere.
        let _ = self.input.send(data.as_bytes().to_vec());
    }

    pub fn resize(&self, cols: u16, rows: u16) -> Result<(), String> {
        self.master.resize(size(cols, rows)).map_err(fail)
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.killer.kill();
    }
}
