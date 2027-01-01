# ostools

> **Status: partly verified.** This guide is based on the file tree, `Cargo.toml`, the start of `README.md` and the previous guide. Source files, `build.rs` and `tauri.conf.json` were not read. Statements marked *(inferred)* come from file names, dependencies or usual Tauri behavior and should be checked against the code.

## Overview

Harbormaster (crate `harbormaster`) is a desktop tool for Windows, macOS and Linux. It monitors ports, manages files in two panes, works with Git, tests HTTP APIs and manages passwords. It is a Rust and Tauri 2 rebuild of the Electron app in `../hafenmeister`.

The crate is at the repository root.

## Commands

```bash
cargo run --release                          # build and start the app
cargo test                                   # all tests
cargo test --test core                       # only tests/core.rs
cargo test --test core <name>                # tests in core.rs whose name contains <name>
cargo clippy --all-targets -- -D warnings    # lint, warnings are errors
cargo build --release                        # binary in target/release/
```

**Verification gate:** `cargo test` and `cargo clippy --all-targets -- -D warnings` must both pass. Tests don't exercise the UI in a window, so check UI changes by running the app.

Installers (.app, .msi, .deb) use the Tauri CLI. The README says this path is **not yet tested**:

```bash
cargo install tauri-cli --version '^2'
cargo tauri build
```

Prerequisites: Rust 1.92 or newer, WebView2 on Windows, and the Tauri system packages (WebKitGTK) on Linux. Node.js is not needed.

## Tech Stack

- **Rust** (edition 2021, resolver 3) and **Tauri 2** with the `custom-protocol`, `protocol-asset` and `unstable` features
- **Frontend:** plain HTML, CSS and JavaScript in `ui/`, with no npm or bundler. CodeMirror, xterm.js and the Archivo font are vendored there.
- **System and files:** `sysinfo`, `portable-pty`, `notify`, `trash`, `filetime`, `fs4`, `drag`, `arboard`
- **Network:** `ureq` (with `platform-verifier`), `url`
- **Secrets:** `argon2`, `aes-gcm`, `keyring`
- **Formats:** `zip`, `roxmltree`, `rusqlite` (bundled SQLite), `pulldown-cmark`, `serde_json`, `serde_norway` (YAML)
- **Tauri plugins:** opener, single-instance

## Architecture

The expected flow is view script → `ui/bridge.js` → Tauri command → Rust module, with results returning the same way *(inferred)*. `src/main.rs` and `src/lib.rs` are the likely entry point and command registration.

Feature areas, paired by file name *(inferred)*:

| Area | Rust (`src/`) | UI (`ui/`) |
|---|---|---|
| Ports and network | `net` | `ports` |
| Files and archives | `files`, `archive` | `files`, `dnd`, `favorites`, `find` |
| Git and patches | `git`, `patch` | `git` |
| API testing | `api` | `apitest` |
| Passwords | `secrets` | `passwords` |
| Terminal and browser | `term`, `browser` | `terminal`, `browser` |
| Preview and SQLite | `preview`, `sqlite` | `preview`, `sqliteview`, `editor`, `imageedit` |
| Office documents | `docx*`, `xlsx*`, `pptx*` | `docxedit`, `xlsxedit`, `pptxview`, `pptxchart` |

Office files appear to be handled directly as ZIP and XML (`zip`, `roxmltree`), not through an office library *(inferred)*. When editing them, check that content the app doesn't understand survives a save.

### Adding or changing a feature

If the flow above holds, a new operation usually needs:

1. Logic in the relevant Rust module
2. A `#[tauri::command]` function, registered in the invoke handler
3. An entry in `ui/bridge.js`
4. A caller in the view script, with new UI text added through `ui/i18n.js`
5. A test in `tests/core.rs` for the Rust behavior

Keep command names, argument names and result shapes consistent across Rust and JavaScript. Tauri maps argument names between `camelCase` and `snake_case` by default, so check the command attributes.

### Conventions and cautions

- **Languages:** the UI offers German, English and Simplified Chinese, plus "follow system". Unsupported system languages fall back to English. Add new strings for all three.
- **Themes:** light, dark and "follow system". Check style changes in both light and dark.
- **Settings:** changes take effect immediately and survive a restart.
- **Favorites:** when a target is renamed or moved, the stored path stays unchanged. This is documented behavior.
- **Embedded UI:** with `custom-protocol`, UI files are likely embedded at build time, so rebuild after editing `ui/` *(inferred)*.
- **Dependency features are trimmed:** `zip` enables only `deflate` and `chrono`, and `sysinfo` only `system`. Check `Cargo.toml` before using other functionality from these crates.
- **Platforms:** `libc` is Unix-only and `same-file` is Windows-only. Keep platform-specific code behind `cfg` and consider all three systems.
- Keep filesystem and network access in Rust, and expose narrow commands to the UI.
- Treat paths, ports and process identifiers from the UI as untrusted, especially for destructive operations.
- Tauri permissions are declared in `capabilities/default.json`. A rejected plugin or core API call may be missing a permission there.
- `gen/schemas/` is generated by the Tauri build. Don't edit it by hand.
- Check `tauri.conf.json` for the frontend directory, window settings, content security policy, asset protocol scope and bundle icons.
- Keep the license files in `ui/` with the vendored assets.

## To complete this guide

Read the rest of `README.md`, then `build.rs`, `tauri.conf.json`, `capabilities/default.json`, `src/*.rs`, `ui/bridge.js`, `ui/index.html` and `tests/core.rs`. Replace the inferred statements with the real command surface, script load order and platform-specific behavior.

<!-- Generated by Fena Init. Edit freely; the worker reads this file as project context. -->
