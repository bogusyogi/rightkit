# rightkit-build-helpers 0.1.0 registry consumer

Standalone consumer, outside the workspace, pinning `rightkit-build-helpers =0.1.0` exactly. It reads a manifest it wrote to a temporary folder and runs the Tauri config step for its own target, which must leave `TAURI_CONFIG` as it was.
