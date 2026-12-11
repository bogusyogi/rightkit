# Reference applications

Every `gate.json`, `rust-toolchain.toml` and workflow here was written by
`rightkit sync` from the `rightkit.json` beside it. RightKit's tests fail if any
of them differs from what the generator writes
(`TestTheReferenceApplicationsAreInSync`).

| Folder | Kind | Visibility | Shows | Verified here |
|---|---|---|---|---|
| `minimal/` | one Rust workspace | private | the smallest contract; package and release to a folder | through the real gate, end to end |
| `tauri-multi/` | Tauri app + tools workspace | public | frontend as a setup output, a sidecar, a bundled resource, a declared variable, a shared path crate, features aligned with the bundler, the generated workflow, GitHub release | `gate-standard` met; Class A through the real gate; **not compiled** |
| `configs/rust-library/` | Rust library | public | doctests; CI on three systems | generated only |
| `configs/go-service/` | Go service | private | an application-declared check | generated only |
| `configs/web-frontend/` | web frontend | private | `custom` kind with setup, lint, build, tests | generated only |
| `configs/mobile/` | Rust core + iOS + Android | private | workspaces limited to a system; native tools under the gate's stand-ins | generated only |

The `configs/` folders hold configuration only, not sources.

Private and public differ in exactly three things: `"visibility"`, the `ci`
key in the generated `gate.json`, and the workflow file. Compare `minimal/`
with `configs/rust-library/`.
