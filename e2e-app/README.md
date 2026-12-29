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

Run from the clean RightKit repository root. Build the `qa-owner-go`,
`rightkit-agent-tools`, `e2e-app-node`, `e2e-app` & `e2e-app-qa` workspaces
through Gate at the same commit. Keep the same Gate home for the run.
Use the stored `qa-journeys` binary, set `RKE2E_QA=1` only for the supervised
run & pass `--root e2e-app`. Save the output of `gate stored . --commit "$SHA" --to build --workspace ID`
for `e2e-app-qa`, `e2e-app` & `rightkit-agent-tools` outside the checkout, then run
`qa-journeys run --root e2e-app --commit "$SHA" --stored "$QA" --stored "$APP" --stored "$TOOLS" --out "$OUT"`.
Choose a new evidence directory outside the checkout. The worker verifies
the private entry, engine & controller against their stored SHA-256 digests
before opening a session. Missing or stale outputs block the run.
Set `RKE2E_EVIDENCE` to an existing folder to keep the pictures of a passing run;
without it only a failed run keeps them.
