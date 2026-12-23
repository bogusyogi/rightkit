# rightkit-document-workspace

Document workspace store: recent files, pinned files and folders, per-document view state and tab session in one SQLite file, with corruption quarantine and path purge.

Moved into RightKit from ViewRight (src-tauri persistence.rs, migrations/0001_init.sql) on 2026-11-01.

## Command bodies (0.1.1)

Besides the store, the crate holds the viewer command bodies as synchronous functions that return `WorkspaceError`: `library` (recent files, pins, view state, tab session), `document_io` (read, write, copy, sibling images, file watching), `explorer` (locations, listings, folder watches, reveal), `markdown_resources` (reference inspection, pasted-asset save, commit, rollback) and `settings` (`SettingsStore`). The host implements three traits: `PathGrants` (its path-grant broker), `DocumentBackend` (format classification and document IO) and `WorkspaceWatcher` (OS watchers), and puts its IPC layer over them; a Tauri host takes that layer from the `tauri-host` feature (below).

## Tauri host (feature `tauri-host`)

`tauri_host` holds the `#[tauri::command]` functions over this crate, the `PathBroker` adapter over the shell's broker, the file and folder watchers, and the dialog, PDF, OCR and HTML-preview commands. The app fills one `DocumentHost` (name, home, site policies, OCR worker switch, log sink, dialog labels, save header), passes it to `tauri_host::manage`, manages a `PathBroker` in its setup and lists the commands by module path in its handler list. The older settings document is opened with `tauri_host::settings::settings_store`.
