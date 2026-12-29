# RightKit desktop integration fixture

This unpublished fixture exercises shared packages together. See `docs/map/` for package relationships. Start new apps from `desktop-app-template`.

## Who supervises, who hosts

- **`rightkit-job-queue` supervises the engine.** `EngineSupervisor` owns the `rke2e-engine` child: it boots it at setup, restarts
  it on demand within 5 per minute, and bounds each call with a deadline. A call that outlives its deadline kills the engine and
  fails; it is never replayed, because the command may already have run.
- **`rightkit-tauri-shell` hosts the window.** `Shell::builder("rke2e").plugin()` goes first, so single-instance arbitration runs
  before any other plugin. Commands are registered through `rightkit_tauri_shell::handler![...]`, which adds the shell's own.

## Data and journeys

The engine and shell share `rke2e_protocol::app_data_root()`. The unpublished
`rke2e-dev` entry owns the protected session. Use disposable data and credentials
until restoration has been verified on both desktops.

Use the [shared runner](../docs/RUNNING-JOURNEYS.md) with Gate outputs
for this commit. Selectors cover the engine contract, window startup
and first-run persistence across restart. Record observations, expected
results and recovery outcomes separately. Never package the dev entry.
