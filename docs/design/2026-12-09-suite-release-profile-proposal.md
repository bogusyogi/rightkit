# One suite-wide release profile: audit and proposal (orthic#32 part 2)

Status: **proposal for Adrian.** Nothing here changes a profile. The release profile is his decision (orthic#32). Written 9 December 2026 by the RightKit CodeRight asks lane; measured on Linux at RightKit `cddf3558`.

## 1. Every Cargo profile table in RightKit

| Manifest | Tables | Keys |
|---|---|---|
| `Cargo.toml` (root workspace) | `[profile.dev]`, `[profile.test]`, each with `package."*"` and `build-override`; `[profile.release-iterate]` with `package."*"`; `dev`/`test` package overrides for `rightkit-record` and `blake3` | dev/test: `debug = "line-tables-only"`, dependencies `debug = false`, build scripts `opt-level = 0`; release-iterate: `inherits = "release"`, `opt-level = 1`, `lto = false`, `codegen-units = 16`, `incremental = true`, `strip = "none"`; `rightkit-record` and `blake3` at `opt-level = 3` in dev and test. **No `[profile.release]`**, so Cargo's defaults: `opt-level = 3`, no cross-crate LTO (`lto = false`, thin-local within a crate), `codegen-units = 16`, `debug = 0`, `strip = "none"`, `panic = "unwind"` |
| `ci/consumers/wv2-0_38/Cargo.toml` | `[profile.release-iterate]` | as the root's |
| `crates/rightkit-mesh-ffi/Cargo.toml` | `release`, `dev`, `test`, `release-iterate` (with overrides) | release: `panic = "unwind"`; the rest as the root's |
| `desktop-app-template/Cargo.toml` | `[profile.release]` | `panic = "unwind"` (rightkit#2159 adds `strip = "symbols"`) |
| `desktop-app-template/qa-e2e/Cargo.toml` | `[profile.release]` | `opt-level = 3`, `lto = "thin"`, `codegen-units = 4`, `strip = "symbols"`, `panic = "unwind"` |
| `e2e-app/Cargo.toml` | `[profile.dev]` with `package."*"`, `[profile.release]` | dev: `opt-level = 1`, `debug = "line-tables-only"`, `strip = "none"`, `debug-assertions`, `overflow-checks`, `lto = "off"`, `panic = "unwind"`, `incremental`, `codegen-units = 256`, `rpath = false`; dependencies `incremental = false`, `codegen-units = 16`. release: `panic = "unwind"` |
| `swift/RightKitSwift/native/Cargo.toml` | `[profile.release]`, `[profile.dev]` with `package."*"` | release: `panic = "unwind"`, `strip = "none"`; dev as e2e-app's |
| `packages/release/templates/cargo-profiles.toml` (the template apps follow) | `[profile.release]` | `panic = "unwind"` (rightkit#2159 adds `strip = "symbols"`) |

RightKit's own CI builds with `--profile release-iterate` (`scripts/ci/runtime-qualify.mjs`), although the profile rule calls that profile retired. Apps are judged; RightKit's own repository is judged per unit.

## 2. What the profile rule enforces today

`packages/release/cargo-profile-contract.mjs`, run by `right-release` before a build (`cargo-profile-contract`) and, for the `profile-extra` finding only, by the gate:

- `[profile.release] panic` must equal the template's (`"unwind"`). With rightkit#2159, every key of the template's `[profile.release]` must be present with its value, so `strip = "symbols"` too (Adrian's ruling K7, orthic#35).
- Any profile table other than `release` is refused (`profile-extra`), in the workspace root and in every member manifest; `release-iterate` and anything inheriting it are refused as retired.
- A `cfg(debug_assertions)` branch that reads an environment variable is refused (`debug-assertions-env`; source scan).
- Folders listed in `cargoProfileExempt`, and `qa/` and `benchmarks/`, are not judged.

It does **not** check `opt-level`, `lto`, `codegen-units`, `debug` or `strip` (before #2159). Each app sets those itself. orthic#32 records CodeRight's engine at `lto = "thin"`, `codegen-units = 1`, `opt-level = 3`, and Pulse at `panic = "unwind"` only.

The constraint that shapes everything below is GATE-CONTRACT GC-A07: **one release profile, used by every gate build** (check, clippy, the test compile and the installer). Whatever the release profile costs, every edit-and-build loop pays it.

## 3. Benchmark

**Setup.** Linux x86_64, 2 cores, 7 GB, rustc 1.97 with `--ignore-rust-version`. The pinned 1.99.1 can't be downloaded in this container. `CARGO_INCREMENTAL=0`, no sccache, `--locked --offline`, at RightKit `cddf3558` in a worktree no one else touched. Each setting was applied to Cargo's default release profile through `CARGO_PROFILE_RELEASE_*` and run once on a fresh target folder. Each run measures:

- **cold:** the whole graph from nothing;
- **warm:** no change;
- **one-leaf edit, binary:** touch the binary's `main.rs`. This is mostly link time, with LTO included;
- **one-leaf edit, app library:** touch the app crate's `lib.rs`;
- **deep edit:** touch `rightkit-fs`, which most of the graph depends on.

**Sizes:**
- **as built:** Cargo's output with the setting under test;
- **stripped:** the same binary after `strip`, which is what `strip = "symbols"` ships (rightkit#2159).

Two binaries, chosen because no Tauri app can be built here (no WebKitGTK):
- `rightkit-qa` (the QA runner, 131 crates);
- `membrane` from `rightkit-context` (300 crates).

### rightkit-qa (131 crates)

| Setting | Cold | Warm | Edit binary (link) | Edit app library | Deep edit | As built | Stripped |
|---|---|---|---|---|---|---|---|
| current (Cargo default: opt 3, no LTO, 16 units) | 189.0 s | 0.6 s | **2.8 s** | 61.2 s | 70.1 s | 14.18 MB | 10.73 MB |
| thin LTO, 8 units | 162.2 s | 0.5 s | 57.1 s | 80.5 s | 89.9 s | 13.23 MB | 10.30 MB |
| thin LTO, 16 units | 149.8 s | 0.6 s | 62.6 s | 78.1 s | 97.7 s | 13.63 MB | 10.50 MB |
| thin LTO, 1 unit (CodeRight's engine, for reference) | 184.2 s | 0.4 s | 46.5 s | 113.4 s | 115.3 s | 10.80 MB | 9.18 MB |

### membrane (300 crates)

| Setting | Cold | Warm | Edit binary | Edit app library | Deep edit | As built | Stripped |
|---|---|---|---|---|---|---|---|
| current | 411.5 s | 0.6 s | **84.9 s** | 79.6 s | 223.3 s | 94.85 MB | 85.61 MB |
| thin LTO, 8 units | 364.7 s | 0.5 s | 157.8 s | 162.8 s | 225.0 s | 93.78 MB | 85.53 MB |
| thin LTO, 16 units | 386.8 s | 0.6 s | 177.1 s | 178.1 s | 241.5 s | 94.04 MB | 85.33 MB |

### What the numbers say

- **Edits get much slower with thin LTO.** The one-leaf edit that is nearly all link goes from 2.8 s to 47–63 s on `rightkit-qa`. On `membrane` it adds 73–92 s to every binary or library edit. GC-A07 makes the release profile the profile of every gate build, so every edit loop in every app would pay this.
- **Cold builds are faster with thin LTO** (6–21 % here). With LTO, Cargo builds dependencies as bitcode and generates machine code once at the end, instead of machine code for every crate. A cold build is the rare case when caches are warm.
- **The binaries barely shrink.** After stripping, thin LTO saves 2–4 % on `rightkit-qa` and 0.1–0.3 % on `membrane` (most of membrane's size is not code LTO can remove). Only one codegen unit makes a real difference (−14 % on `rightkit-qa`), and it has the slowest edits.
- **8 vs 16 units with thin LTO:** no consistent winner. 8 was mostly faster on edits; 16 was faster cold on `rightkit-qa` but slower cold on `membrane`.
- **Not measured: run-time speed.** LTO usually makes hot code faster. Whether that matters for any Right app's workload is a separate measurement, best done on a real app on the Mac and the Dell.

### Limits

- Linux only, on 2 cores. More cores help parallel codegen, so 16 units would gain relative to 8 and 1.
- rustc 1.97, not 1.99.1.
- One run per setting, so expect a few percent of noise.
- Non-Tauri binaries only.
- Windows (MSVC `link.exe`) and macOS (`ld64`) link times differ from lld's, so the edit-binary column will move there.

## 4. Proposal (for Adrian; nothing is applied)

**One suite-wide release profile, in the template, enforced by the profile rule:**

```toml
[profile.release]
opt-level = 3
lto = false          # Cargo's default: thin-local LTO inside each crate only
codegen-units = 16
panic = "unwind"
strip = "symbols"    # K7, orthic#35 (rightkit#2159)
```

Why:
- **Edit cost.** GC-A07 makes this the profile of every build, not only the shipped one. Thin LTO would add about a minute or more to every edit loop on these machines. In return, stripped binaries shrink by a few percent at most.
- **The rule can enforce it.** The template's keys are already required by the rule (rightkit#2159), so adopting this means adding `opt-level`, `lto` and `codegen-units` to the template. Each app then drops its own values in its own lane.
  - CodeRight's engine (`lto = "thin"`, `codegen-units = 1`) would lose its LTO. Its edit loops would get faster and its binary larger (about 14 % on `rightkit-qa`'s scale).

**Alternatives, if Adrian weighs size or run-time speed above edit time:**
- thin LTO with 16 codegen units. This is the cold-build winner on the small binary, at about +60–90 s per edit.
- thin LTO with 1 codegen unit. Smallest binaries, slowest edits.

Either can be decided only after a run-time measurement on a real app.

**Also for Adrian, outside the profile itself:** RightKit's own CI still builds with `release-iterate` (`scripts/ci/runtime-qualify.mjs`), which the rule calls retired for apps.
