# rightkit-ingest-tauri

The Tauri side of a desktop app that turns links and files into a local library. It opens the
window, supervises the `rightkit-ingest-engine` sidecar, registers the commands the page calls, and
wires the licence, the agreement receipt, iCloud sync, the in-app sign-in and diagnostics.

## Host contract

The crate names no product. The app's `main` is one call:

```rust,ignore
fn main() {
    rightkit_ingest_tauri::startup::start(
        &rightkit_ingest_tauri::startup::NoExtension,
        my_shell_config(),
        || tauri::generate_context!(),
    );
}
```

`my_shell_config()` is a `shell_config::ShellConfig`. It holds the
`rightkit_ingest_protocol::host::IngestHostConfig` the engine also installs, and what only the shell
names. Many of these are an installed app's data: changing one looks like a lost library, licence,
agreement or sync zone.

A program that calls `startup::hold_single_instance` or `contract::app_data_root` before `start`
calls `shell_config::install` first.

`contract::work_paths(root)` names the folder and files under a data root that change when the user
makes new work, for a private tester entry point that protects the real data.

The app keeps `tauri.conf.json`, its capability files, its build script, its icons and its direct
dependencies on the Tauri plugins those capability files name.

The page calls the app's API through the `brand_request` command.
