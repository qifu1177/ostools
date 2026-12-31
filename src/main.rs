#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use harbormaster::{api, archive, files, git, msg, net, preview, secrets, term};
use notify::{RecursiveMode, Watcher};
use serde::Serialize;
use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex, MutexGuard};
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager, State};

#[derive(Default)]
struct Jobs(Mutex<HashMap<String, Arc<AtomicBool>>>);
#[derive(Default)]
struct Watchers(Mutex<HashMap<u8, notify::RecommendedWatcher>>);
// Unter Linux verschwindet der Inhalt der Zwischenablage mit dem Objekt, deshalb bleibt es erhalten.
#[derive(Default)]
struct Clip(Mutex<Option<arboard::Clipboard>>);

#[derive(Default)]
struct Terminals(Mutex<HashMap<String, term::Session>>);
#[derive(Default)]
struct Pages(Mutex<Option<preview::Page>>);

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

#[derive(Clone, Serialize)]
struct WithId<T: Serialize + Clone> {
    id: String,
    #[serde(flatten)]
    data: T,
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Result<T, String> + Send + 'static) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(f).await.map_err(|e| e.to_string())?
}

/// Wie blocking, aber über job_cancel abbrechbar.
async fn job<T: Send + 'static>(
    jobs: State<'_, Jobs>,
    id: String,
    f: impl FnOnce(&AtomicBool) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let cancel = Arc::new(AtomicBool::new(false));
    lock(&jobs.0).insert(id.clone(), cancel.clone());
    let result = blocking(move || f(&cancel)).await;
    lock(&jobs.0).remove(&id);
    result
}

#[tauri::command]
async fn ports_list() -> Result<Vec<net::PortEntry>, String> {
    blocking(net::list_ports).await
}
#[tauri::command]
async fn ports_end(req: net::EndRequest) -> Result<&'static str, String> {
    blocking(move || net::end_process(&req)).await
}
#[tauri::command]
async fn ports_scan(app: AppHandle, jobs: State<'_, Jobs>, id: String, req: net::ScanRequest) -> Result<net::ScanResult, String> {
    let event_id = id.clone();
    job(jobs, id, move |cancel| {
        net::scan(&req, &|data| drop(app.emit("scan", WithId { id: event_id.clone(), data })), cancel)
    })
    .await
}
#[tauri::command]
fn job_cancel(jobs: State<'_, Jobs>, id: String) {
    if let Some(c) = lock(&jobs.0).get(&id) {
        c.store(true, Ordering::Relaxed);
    }
}

#[tauri::command]
async fn files_list(path: String) -> Result<files::Listing, String> {
    blocking(move || files::list(&path)).await
}

#[tauri::command]
async fn files_search(app: AppHandle, jobs: State<'_, Jobs>, id: String, path: String, query: String, regex: bool, content: bool, hidden: bool) -> Result<files::Matches, String> {
    let event_id = id.clone();
    job(jobs, id, move |cancel| {
        files::search(&path, &query, regex, content, hidden, &|data| drop(app.emit("search", WithId { id: event_id.clone(), data })), cancel)
    })
    .await
}

#[derive(Serialize)]
struct Places {
    folders: Vec<files::Place>,
    drives: Vec<files::Place>,
}
#[tauri::command]
async fn files_places(app: AppHandle) -> Result<Places, String> {
    let p = app.path();
    let known = [
        ("place.home", p.home_dir()),
        ("place.desktop", p.desktop_dir()),
        ("place.documents", p.document_dir()),
        ("place.downloads", p.download_dir()),
    ];
    let folders = known
        .into_iter()
        .filter_map(|(name, dir)| dir.ok().filter(|d| d.exists()).map(|d| files::Place { name: name.into(), path: d.to_string_lossy().into_owned() }))
        .collect();
    let drives = blocking(|| Ok(files::drives())).await?;
    Ok(Places { folders, drives })
}
#[tauri::command]
async fn files_mkdir(dir: String, name: String) -> Result<String, String> {
    blocking(move || files::mkdir(&dir, &name)).await
}
#[tauri::command]
async fn files_mkfile(dir: String, name: String) -> Result<String, String> {
    blocking(move || files::mkfile(&dir, &name)).await
}
#[tauri::command]
async fn files_rename(src: String, name: String) -> Result<String, String> {
    blocking(move || files::rename(&src, &name)).await
}
#[tauri::command]
async fn files_conflicts(sources: Vec<String>, dest: String) -> Result<Vec<files::Clash>, String> {
    blocking(move || files::conflicts(&sources, &dest)).await
}
#[tauri::command]
async fn files_transfer(
    app: AppHandle,
    jobs: State<'_, Jobs>,
    id: String,
    req: files::TransferRequest,
) -> Result<files::TransferResult, String> {
    let event_id = id.clone();
    job(jobs, id, move |cancel| {
        files::transfer(&req, &|data| drop(app.emit("transfer", WithId { id: event_id.clone(), data })), cancel)
    })
    .await
}

#[tauri::command]
async fn files_zip(app: AppHandle, jobs: State<'_, Jobs>, id: String, sources: Vec<String>, dest: String) -> Result<archive::Archived, String> {
    let event_id = id.clone();
    job(jobs, id, move |cancel| {
        archive::zip(&sources, &dest, &|data| drop(app.emit("transfer", WithId { id: event_id.clone(), data })), cancel)
    })
    .await
}
#[tauri::command]
async fn files_unzip(app: AppHandle, jobs: State<'_, Jobs>, id: String, sources: Vec<String>, dest: String) -> Result<archive::Archived, String> {
    let event_id = id.clone();
    job(jobs, id, move |cancel| {
        archive::unzip(&sources, &dest, &|data| drop(app.emit("transfer", WithId { id: event_id.clone(), data })), cancel)
    })
    .await
}

fn to_trash(path: &Path) -> Result<(), trash::Error> {
    #[allow(unused_mut)]
    let mut ctx = trash::TrashContext::default();
    // Ohne Umweg über den Finder, der erst eine Automations-Freigabe verlangen würde
    #[cfg(target_os = "macos")]
    {
        use trash::macos::{DeleteMethod, TrashContextExtMacos};
        ctx.set_delete_method(DeleteMethod::NsFileManager);
    }
    ctx.delete(path)
}
/// Liefert die Namen der Einträge, die nicht gelöscht werden konnten.
#[tauri::command]
async fn files_trash(paths: Vec<String>) -> Result<Vec<String>, String> {
    blocking(move || {
        Ok(paths
            .iter()
            .map(PathBuf::from)
            .filter(|p| !p.is_absolute() || to_trash(p).is_err())
            .map(|p| p.file_name().map_or_else(String::new, |n| n.to_string_lossy().into_owned()))
            .collect())
    })
    .await
}
/// Natives Ziehen in andere Programme. Kehrt erst zurück, wenn losgelassen oder abgebrochen wurde.
#[tauri::command]
async fn files_drag(window: tauri::WebviewWindow, paths: Vec<String>, moving: bool) -> Result<(), String> {
    let paths = files::drag_paths(&paths)?;
    let (tx, rx) = mpsc::channel();
    let target = window.clone();
    window
        .run_on_main_thread(move || {
            #[cfg(any(target_os = "macos", windows))]
            let handle = target;
            #[cfg(not(any(target_os = "macos", windows)))]
            let Ok(handle) = target.gtk_window() else { return };
            let done = tx.clone();
            let started = drag::start_drag(
                &handle,
                drag::DragItem::Files(paths),
                drag::Image::Raw(include_bytes!("../icons/drag.png").to_vec()),
                move |_, _| drop(done.send(Ok(()))),
                drag::Options { mode: if moving { drag::DragMode::Move } else { drag::DragMode::Copy }, ..Default::default() },
            );
            if let Err(e) = started {
                let _ = tx.send(Err(e.to_string()));
            }
        })
        .map_err(|e| e.to_string())?;
    blocking(move || rx.recv().map_err(|e| e.to_string())?).await
}
#[tauri::command]
async fn files_open(path: String) -> Result<(), String> {
    blocking(move || tauri_plugin_opener::open_path(path, None::<&str>).map_err(|e| e.to_string())).await
}
#[tauri::command]
async fn files_reveal(path: String) -> Result<(), String> {
    blocking(move || tauri_plugin_opener::reveal_item_in_dir(path).map_err(|e| e.to_string())).await
}

/// Gibt genau diese Datei für die Anzeige von Bild, Video oder PDF frei.
#[tauri::command]
fn preview_allow(app: AppHandle, path: String) -> Result<(), String> {
    app.asset_protocol_scope().allow_file(path).map_err(|e| e.to_string())
}
/// Merkt sich die HTML-Seite, die der Rahmen gleich unter preview:// abruft.
#[tauri::command]
fn preview_page(pages: State<'_, Pages>, path: String, html: String) -> Result<(), String> {
    let path = Path::new(&path);
    let (Some(folder), Some(name)) = (path.parent(), path.file_name()) else { return Err(msg("err.not_text", &[])) };
    *lock(&pages.0) = Some(preview::Page { folder: folder.into(), name: name.to_string_lossy().into_owned(), html });
    Ok(())
}
fn page_response(app: &AppHandle, request: &str) -> tauri::http::Response<Vec<u8>> {
    let found = lock(&app.state::<Pages>().0).as_ref().and_then(|page| preview::page_file(page, request));
    let (status, (mime, body)) = found.map_or((404, ("text/plain", Vec::new())), |f| (200, f));
    let mut response = tauri::http::Response::new(body);
    *response.status_mut() = tauri::http::StatusCode::from_u16(status).unwrap_or_default();
    for (name, value) in [
        ("content-type", mime),
        ("content-security-policy", preview::PAGE_CSP),
        ("x-content-type-options", "nosniff"),
        ("cache-control", "no-store"),
    ] {
        response.headers_mut().insert(name, tauri::http::HeaderValue::from_static(value));
    }
    response
}
#[tauri::command]
async fn preview_read(path: String) -> Result<preview::Text, String> {
    blocking(move || preview::read_text(&path)).await
}
#[tauri::command]
async fn preview_write(path: String, text: String, crlf: bool, expected: Option<f64>) -> Result<preview::Saved, String> {
    blocking(move || preview::write_text(&path, &text, crlf, expected)).await
}
#[tauri::command]
async fn preview_read_image(path: String) -> Result<tauri::ipc::Response, String> {
    blocking(move || preview::read_image(&path)).await.map(tauri::ipc::Response::new)
}
/// Die Bilddaten kommen roh statt als JSON-Liste, siehe preview::write_image.
#[tauri::command]
async fn preview_write_image(request: tauri::ipc::Request<'_>) -> Result<preview::Saved, String> {
    let tauri::ipc::InvokeBody::Raw(body) = request.body() else { return Err(msg("err.not_image", &[])) };
    let body = body.clone();
    blocking(move || preview::write_image(&body)).await
}
#[tauri::command]
async fn preview_markdown(text: String) -> Result<String, String> {
    blocking(move || Ok(preview::markdown(&text))).await
}

#[derive(Clone, Serialize)]
struct Changed {
    pane: u8,
    dir: String,
}
#[tauri::command]
fn files_watch(app: AppHandle, watchers: State<'_, Watchers>, pane: u8, dir: String) {
    let mut map = lock(&watchers.0);
    map.remove(&pane);
    let (tx, rx) = mpsc::channel();
    let watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
        // Reines Lesen (auch das eigene Auflisten) ist keine Änderung.
        if event.map_or(true, |e| !e.kind.is_access()) {
            let _ = tx.send(());
        }
    });
    // Ohne Benachrichtigungen (z. B. Netzlaufwerk) bleibt das Neuladen über den Knopf.
    let Ok(mut watcher) = watcher else { return };
    if watcher.watch(Path::new(&dir), RecursiveMode::NonRecursive).is_err() {
        return;
    }
    map.insert(pane, watcher);
    // Endet von selbst, sobald der Beobachter verworfen wird
    std::thread::spawn(move || {
        while rx.recv().is_ok() {
            while rx.recv_timeout(Duration::from_millis(250)).is_ok() {}
            let _ = app.emit("changed", Changed { pane, dir: dir.clone() });
        }
    });
}

#[derive(Clone, Serialize)]
struct Output {
    bytes: Vec<u8>,
}
#[tauri::command]
fn term_open(app: AppHandle, terms: State<'_, Terminals>, id: String, dir: String, cols: u16, rows: u16) -> Result<(), String> {
    let (out, event_id) = (app.clone(), id.clone());
    let exit_id = id.clone();
    let session = term::Session::open(
        &dir,
        cols,
        rows,
        move |b| drop(out.emit("term", WithId { id: event_id.clone(), data: Output { bytes: b.to_vec() } })),
        move || drop(app.emit("term-exit", exit_id)),
    )?;
    lock(&terms.0).insert(id, session);
    Ok(())
}
#[tauri::command]
fn term_write(terms: State<'_, Terminals>, id: String, data: String) {
    if let Some(s) = lock(&terms.0).get(&id) {
        s.write(&data);
    }
}
#[tauri::command]
fn term_resize(terms: State<'_, Terminals>, id: String, cols: u16, rows: u16) -> Result<(), String> {
    lock(&terms.0).get(&id).map_or(Ok(()), |s| s.resize(cols, rows))
}
#[tauri::command]
fn term_close(terms: State<'_, Terminals>, id: String) {
    lock(&terms.0).remove(&id);
}

#[tauri::command]
async fn git_load(dir: String) -> Result<git::Repo, String> {
    blocking(move || git::load(&dir)).await
}
#[tauri::command]
async fn git_details(root: String, hash: String) -> Result<git::Details, String> {
    blocking(move || git::details(&root, &hash)).await
}
#[tauri::command]
async fn git_history(root: String, hash: String, path: String) -> Result<Vec<git::Revision>, String> {
    blocking(move || git::history(&root, &hash, &path)).await
}
#[tauri::command]
async fn git_blame(root: String, hash: String, path: String) -> Result<git::Blame, String> {
    blocking(move || git::blame(&root, &hash, &path)).await
}
#[tauri::command]
async fn git_diff(root: String, target: git::Target) -> Result<String, String> {
    blocking(move || git::diff(&root, &target)).await
}
#[tauri::command]
async fn git_act(root: String, action: git::Action) -> Result<(), String> {
    blocking(move || git::act(&root, &action)).await
}

#[tauri::command]
async fn api_send(req: api::Request) -> Result<api::Response, String> {
    blocking(move || api::send(&req)).await
}
#[tauri::command]
async fn api_import(source: String) -> Result<api::Spec, String> {
    blocking(move || api::import(&source)).await
}

#[tauri::command]
fn clipboard_write(clip: State<'_, Clip>, text: String) -> Result<(), String> {
    let mut slot = lock(&clip.0);
    if slot.is_none() {
        *slot = Some(arboard::Clipboard::new().map_err(|e| e.to_string())?);
    }
    slot.as_mut().map_or(Ok(()), |c| c.set_text(text).map_err(|e| e.to_string()))
}

fn data_dir(app: &AppHandle) -> Result<PathBuf, String> {
    app.path().app_data_dir().map_err(|e| e.to_string())
}

// Der entsperrte Tresor. Die Sperre reiht zugleich alle Zugriffe auf zustand.json und tresor.json auf.
static VAULT: Mutex<Option<secrets::Vault>> = Mutex::new(None);

// Alle async: Schlüsselbund und Argon2 dürfen dauern, ohne das Fenster einzufrieren.
async fn with_vault<T: Send + 'static>(
    app: AppHandle,
    f: impl FnOnce(&Path, &mut Option<secrets::Vault>) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let dir = data_dir(&app)?;
    blocking(move || f(&dir, &mut lock(&VAULT))).await
}

#[tauri::command]
async fn state_load(app: AppHandle) -> Result<Option<Value>, String> {
    with_vault(app, |dir, _| secrets::load_state(dir, secrets::keychain_key)).await
}
#[tauri::command]
async fn state_save(app: AppHandle, state: Value) -> Result<(), String> {
    with_vault(app, move |dir, _| {
        if secrets::save_state(dir, state, secrets::keychain_key)? { Ok(()) } else { Err(msg("err.keychain", &[])) }
    })
    .await
}

#[tauri::command]
async fn access_status(app: AppHandle) -> Result<bool, String> {
    with_vault(app, |dir, _| secrets::is_protected(dir)).await
}
#[tauri::command]
async fn access_unlock(app: AppHandle, password: String) -> Result<Value, String> {
    with_vault(app, move |dir, open| {
        let (vault, items) = secrets::unlock(dir, &password, secrets::keychain_key)?;
        *open = Some(vault);
        Ok(items)
    })
    .await
}
#[tauri::command]
async fn access_save(app: AppHandle, items: Value) -> Result<(), String> {
    with_vault(app, move |dir, open| {
        let vault = open.as_ref().ok_or_else(|| msg("err.access_locked", &[]))?;
        secrets::save_entries(dir, vault, &items)
    })
    .await
}
#[tauri::command]
async fn access_lock(app: AppHandle) -> Result<(), String> {
    with_vault(app, |_, open| {
        *open = None;
        Ok(())
    })
    .await
}
#[tauri::command]
async fn access_set(app: AppHandle, current: String, password: String) -> Result<(), String> {
    with_vault(app, move |dir, open| {
        secrets::set_password(dir, &current, &password, secrets::keychain_key)?;
        *open = None;
        Ok(())
    })
    .await
}
#[tauri::command]
async fn access_remove(app: AppHandle, current: String) -> Result<Value, String> {
    with_vault(app, move |dir, open| {
        let items = secrets::remove_password(dir, &current, secrets::keychain_key)?;
        *open = None;
        Ok(items)
    })
    .await
}

// Ohne eigenes Menü schlösse Cmd+W unter macOS das Fenster statt des Tabs.
#[cfg(target_os = "macos")]
fn menu(app: &AppHandle, lang: &str) -> tauri::Result<tauri::menu::Menu<tauri::Wry>> {
    use tauri::menu::{Menu, MenuItem, PredefinedMenuItem as Item, Submenu};
    let [about, hide, others, quit, edit_title, undo, redo, cut, copy, paste, all] = match lang {
        "de" => [
            "Über Harbormaster", "Harbormaster ausblenden", "Andere ausblenden", "Harbormaster beenden",
            "Bearbeiten", "Widerrufen", "Wiederholen", "Ausschneiden", "Kopieren", "Einsetzen", "Alles auswählen",
        ],
        "zh" => [
            "关于 Harbormaster", "隐藏 Harbormaster", "隐藏其他", "退出 Harbormaster",
            "编辑", "撤销", "重做", "剪切", "拷贝", "粘贴", "全选",
        ],
        _ => [
            "About Harbormaster", "Hide Harbormaster", "Hide Others", "Quit Harbormaster",
            "Edit", "Undo", "Redo", "Cut", "Copy", "Paste", "Select All",
        ],
    };
    let own = Submenu::with_items(
        app,
        "Harbormaster",
        true,
        &[
            &Item::about(app, Some(about), None)?,
            &Item::separator(app)?,
            &Item::hide(app, Some(hide))?,
            &Item::hide_others(app, Some(others))?,
            &Item::separator(app)?,
            // Eigener Eintrag: Er schließt das Fenster, damit die Oberfläche nach ungespeicherten Änderungen fragen kann.
            &MenuItem::with_id(app, "quit", quit, true, Some("CmdOrCtrl+Q"))?,
        ],
    )?;
    let edit = Submenu::with_items(
        app,
        edit_title,
        true,
        &[
            &Item::undo(app, Some(undo))?,
            &Item::redo(app, Some(redo))?,
            &Item::separator(app)?,
            &Item::cut(app, Some(cut))?,
            &Item::copy(app, Some(copy))?,
            &Item::paste(app, Some(paste))?,
            &Item::select_all(app, Some(all))?,
        ],
    )?;
    Menu::with_items(app, &[&own, &edit])
}

/// Überträgt Sprache und Farbschema auf die nativen Teile: Menüleiste und Fensterrahmen.
#[tauri::command]
fn set_appearance(app: AppHandle, lang: String, theme: String) -> Result<(), String> {
    app.set_theme(match theme.as_str() {
        "light" => Some(tauri::Theme::Light),
        "dark" => Some(tauri::Theme::Dark),
        _ => None,
    });
    #[cfg(target_os = "macos")]
    app.set_menu(menu(&app, &lang).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    #[cfg(not(target_os = "macos"))]
    let _ = lang;
    Ok(())
}

fn main() {
    let builder = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            if let Some(w) = app.get_webview_window("main") {
                let _ = w.unminimize();
                let _ = w.set_focus();
            }
        }))
        .manage(Jobs::default())
        .manage(Watchers::default())
        .manage(Clip::default())
        .manage(Terminals::default())
        .manage(Pages::default())
        .register_asynchronous_uri_scheme_protocol("preview", |context, request, responder| {
            let app = context.app_handle().clone();
            std::thread::spawn(move || responder.respond(page_response(&app, request.uri().path())));
        });
    #[cfg(target_os = "macos")]
    let builder = builder.menu(|app| menu(app, "en")).on_menu_event(|app, event| {
        if event.id() == "quit" {
            if let Some(w) = app.get_webview_window("main") {
                let _ = w.set_focus();
                let _ = w.close();
            }
        }
    });
    builder
        .invoke_handler(tauri::generate_handler![
            ports_list,
            ports_end,
            ports_scan,
            job_cancel,
            files_list,
            files_search,
            files_places,
            files_mkdir,
            files_mkfile,
            files_rename,
            files_conflicts,
            files_transfer,
            files_zip,
            files_unzip,
            files_trash,
            files_drag,
            files_open,
            files_reveal,
            files_watch,
            preview_allow,
            preview_page,
            preview_read,
            preview_write,
            preview_read_image,
            preview_write_image,
            preview_markdown,
            term_open,
            term_write,
            term_resize,
            term_close,
            git_load,
            git_details,
            git_diff,
            git_history,
            git_blame,
            git_act,
            api_send,
            api_import,
            clipboard_write,
            state_load,
            state_save,
            access_status,
            access_unlock,
            access_save,
            access_lock,
            access_set,
            access_remove,
            set_appearance
        ])
        .run(tauri::generate_context!())
        .expect("Harbormaster konnte nicht gestartet werden");
}
