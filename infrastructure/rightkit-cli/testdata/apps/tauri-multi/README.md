# tauri-multi: a public, multi-workspace Tauri application

Two workspaces in one repository:

- `app`: the Tauri shell (`src-tauri`), the engine it ships as a sidecar
  (`crates/engine`), and a shared crate (`crates/protocol`), in one Cargo
  workspace with one lock file. The frontend (`src/`, Vite) is built once by a
  setup step into `dist/`, which the shell embeds. `resources/defaults.json` is
  a committed bundled resource.
- `tools`: developer tools with a lock file of their own, using
  `crates/protocol` by path. It builds beside `app`.

Written by hand for the build: `rightkit.json`, and `[profile.release]` in the
two Cargo roots. Generated: `gate.json`, `rust-toolchain.toml`,
`.github/workflows/gate.yml`.

Things to notice in the generated `gate.json`:

- `typecheck` is a Class A check; the frontend never reaches a compile with a type error.
- Every compile of `app`, and its test run, is given the same cleared bundle configuration (the sidecar does not exist yet), once for `sh` and once for `cmd`.
- Every compile names `rightapp/custom-protocol`, the feature the bundler builds with, so the bundler reuses what was compiled.
- The package stage stages the sidecar, bundles, and collects the installers into the one declared output.

`tauri.conf.json` has no `beforeBuildCommand`: the floor refuses one.

Status: `gate-standard` says "app standard: met"; Class A passed through the
real gate. **It has not been compiled or bundled** (see `docs/NOT-VERIFIED.md`).
The icons are generated placeholders.
