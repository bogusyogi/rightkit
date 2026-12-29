# Desktop app template (Rust + Tauri + React)

This template is the reference for the rule in `docs/APP-BOUNDARY.md`: an app composes the mandatory packages directly and keeps only its theme, copy, composition and configuration.

The starting point of a Right Suite desktop app: a small, buildable skeleton of the pattern the mature apps share
(ScrapeRight is the reference). It carries **no product behaviour and no real brand**, and it never copies shared code:
every RightKit capability it uses is an exact pin from the published set (`ci/published-versions.json` `registry`), and the app
declares the whole desktop mandatory set (`scripts/ownership/mandatory-set.json`, profile `desktop`) from its first commit.

## Build & release

Run these checks in the app’s own repository after committing the selected source.

```sh
pnpm install --frozen-lockfile
gate standard .
gate preflight . --commit HEAD
gate build . --commit HEAD --workspace rightapp
```

After renaming the app, use its discovered workspace ID in place of `rightapp`. Repeat `--workspace` for each workspace needed. For an actual desktop release, build with `--to package`, then sign and pack the built app on its own system with RightKit's Go tool (`r2-upload/README.md`):

```sh
right-package --app <built app> --commit <sha> --out <folder> --check right-package.json    # says whether it could start
right-package --app <built app> --commit <sha> --out <folder> right-package.json
```

It uploads nothing. `right-upload` does that, and only for a release Adrian asked for.

Frontend development stays in the app. Keep the native build, packaging, QA admission & publication commands out of app scripts and install hooks.

## What is in it

| Area | Files | What it does |
|---|---|---|
| Frontend | `src/`, `vite.config.ts`, `index.html` | `@rightkit/react-shell` `AppShell` (titlebar, caption controls, layout), `@rightkit/platform-ui`, `@rightkit/logs` renderer events, `@rightkit/app-update` update tiers, `@rightkit/tauri` + `@rightkit/tauri-shell` host adapters, `@rightkit/theme` brand tokens; first run (`src/Setup.tsx`: `@rightkit/onboarding`, `@rightkit/legal-ui`, `@rightkit/legal`), Settings (`@rightkit/settings-ui`), licence (`@rightkit/license`), all over the shell's host services (`src/lib/services.ts`) |
| Shell (host) | `src-tauri/` | `rightkit-tauri-shell` hosts the window (hardened webview, window state, single instance, tray and menu hooks, renderer log commands) and registers the settings, legal-receipt and licence services under one caller policy (`src/services.rs`); `rightkit-device` keeps the device identity in the OS credential store; `rightkit-crash` installs the process hook first |
| Supervisor | `src-tauri/src/lib.rs` (`engine_config`, `engine_call`) | `rightkit-job-queue` `EngineSupervisor` owns the engine sidecar: restart budget, per-call deadline, no replay of a timed-out call |
| Engine + CLI | `crates/engine`, `crates/protocol` | the engine serves the `rightkit-job-queue` contract (one command table for `--stdio` frames and the one-shot CLI); `rightapp-protocol` holds the app id, method names and the data root |
| Release | `right-package.json` | Names the installers and the updater archive; `right-package` reads the rest from the app. |
| Legal | `legal/`, `legal-snapshot.config.json`, `src/generated/legal-contract.json` | the six legal documents, the generated manifest and acceptance contract, passing the release legal contract (M12, M14) |
| QA | `journeys.toml`, `qa/go/`, `crates/dev/` | External Go journeys drive the private tester entry against disposable data and credentials. |
| Switches | `switches.json` | the release switch inventory (M23): every environment read in the sources, with the build feature that compiles it out |
| Gate | Native manifests & optional `.gate.toml` | Gate derives the desktop build & the release-critical adapters from committed inputs. |
| Line endings | `.gitattributes` | LF in every checkout, Windows included: the legal documents are hashed byte for byte, `Cargo.lock` and `pnpm-lock.yaml` are held by `--locked`, and any shell script runs under `sh` |
| Mandatory set | `rightkit-mandatory.json`, `.rightkit/ownership-exceptions.json` | the desktop profile declaration and an empty exception ledger |
| Advisory policy | `deny.toml`, `.cargo/audit.toml` | cargo-deny and cargo-audit policy; the ignores mirror RightKit's `ci/advisory-exceptions.json` |
| Brand | `assets/brand/brand.json` -> `src/brand.css` | token file generated into Tailwind v4 `@theme` (`pnpm brand:sync`) |

## Foundation owners

Every desktop row of the mandatory set is declared, so a new app starts complete, and every owner except the database is wired in
code. `rightkit-db` is **declared only** until the engine has product state; it is listed in `placeholders.json` `declaredOnly`, and the
template contract test fails the moment it is wired but still listed.

| Rows | Owner | State |
|---|---|---|
| M1 | `rightkit-tauri-shell`, `rightkit-device`, `@rightkit/tauri` | wired |
| M2 | `@rightkit/react-shell`, `@rightkit/platform-ui`, `@rightkit/theme` | wired |
| M3, M4, M5 | `rightkit-job-queue` (supervisor and contract), `rightkit-child-process` | wired; `rightkit-sidecar` is declared on the engine (the framed transport the contract serves through) |
| M6, M7 | `rightkit-daemon` (`mode`: release or test data root) | wired |
| M8 | `rightkit-fs` (private data directory) | wired |
| M11 | `rightkit-credentials` | wired (through `rightkit-device`) |
| M15, M16 | `rightkit-tauri-shell` `logs`, `@rightkit/logs`, `rightkit-crash` | wired |
| M18 | `@rightkit/app-update` | wired (`src/lib/updates.ts`) |
| M20 | `rightkit-qa-host` | Private tester entry only (`crates/dev/`); the shipped shell registers no tester plugin. |
| M10 | `rightkit-app-settings`, `@rightkit/settings-ui` | wired: the settings document under the data root behind the shell's `rightkit_settings_*` commands (`src-tauri/src/services.rs`), the Settings view (`src/App.tsx`) |
| M14 | `@rightkit/legal`, `@rightkit/legal-ui`, `@rightkit/onboarding` | wired: the first-run agreement gate (`src/Setup.tsx`) records the acceptance in the shell's native legal receipt, which checks it against the generated manifest and contract compiled into the shell and stamps the time itself |
| M12, M13 | `rightkit-license`, `@rightkit/license` | wired: the native licence client behind the `rightkit_license_*` commands, the onboarding licence step and the Settings licence section. Disabled (`mode: disabled`, no network) until the app sets `LICENSE` in `src-tauri/src/services.rs` to its registered appKey, host and public key (bogusyogi/rightkit#272) |
| M17 | `rightkit-http` | wired: `AppHttp`, the app's first-party client pinned to the licence host (HTTPS only); none while licensing is disabled |
| M9 | `rightkit-db` | **declared only** (the engine opens no database yet) |
| M22 | `rightkit-agent-tools` | wired: the engine's CLI contract, `rightapp-engine contract` (every tool with its effect and approval; `crates/engine/src/main.rs`), role `host` in `rightkit-mandatory.json` |

Journeys J-002 and J-003 drive the first run (gate, receipt, settings, relaunch) in the private app entry; the shell's
`services` tests hold the receipt, settings and HTTP rules without a window.

## Who supervises, who hosts

- **`rightkit-job-queue` supervises the engine.** `EngineSupervisor` owns the `rightapp-engine` child: it boots it at setup, restarts
  it on demand within 5 per minute, and bounds each call with a deadline. A call that outlives its deadline kills the engine and
  fails; it is never replayed, because the command may already have run.
- **`rightkit-tauri-shell` hosts the window.** `Shell::builder("rightapp").plugin()` goes first, so single-instance arbitration runs
  before any other plugin. Commands are registered through `rightkit_tauri_shell::handler![...]`, which adds the shell's own.

## Data root

`rightapp_protocol::app_data_root()` resolves the shipped app's directory through
`rightkit_roots::mode`. The shell keeps window state under `shell/`, logs under
`logs/` and crash reports under `crashes/`. The engine keeps its own files beside
them. The private entry supplies a separate root and credential namespace to both
the shell and its engine.

## QA, journeys and what never ships

`journeys.toml` maps J-001 to the CLI and sidecar contract, J-002 to hidden launch
and the doctor call, and J-003 to agreement persistence and restart. The Go
journeys in `qa/go/desktop` drive `rightapp-dev` through `right-ctl`. The
private entry creates a new marked folder and a distinct credential namespace
for each run. A failed close retains the folder for investigation.

Build the private entry and Go journey program through Gate. Run
`qa-journeys check --root .` to check the mappings. For a run, set
`RIGHTAPP_QA=1`, `RIGHTAPP_DEV` and `RIGHTCTL` to absolute executable paths,
and `RIGHTAPP_QA_EVIDENCE` to an existing absolute evidence directory. Supply
Gate's stored records of `qa-go`, `rightapp-dev` and RightKit's
`rightkit-agent-tools`, one `--stored` each, and the exact commit to
`qa-journeys run`. The
journey runner skips unarmed tests, and a skip never passes.

The private binary is never packaged, signed or published. The release entry
has no tester admission, tester plugin or environment override for its data
root. Rust tests use `// rk-test: pure` or `contract` tags.

## Create a new app (checklist)

Work from the **primary checkout** of the new app's repository. Read `docs/rules/release-signing.md` before step 9 and
`docs/rules/rightkit.md` before any Rust command.

1. **Copy and rename.** Copy this directory to the new repository root and `git init`. Replace `RightApp`, `rightapp` and
   `app.rightsuite.rightapp` with the product name, its short name and its bundle id in every text file and file name, but keep
   `r2-rightapps`: that is the upload service. Run `gate lock .` for `Cargo.lock`. Step 6 makes the legal manifest again.
2. **Install.** `pnpm install` (never npm or npx); the template is its own pnpm workspace. `prepare` registers the agent hook and writes no git hook.
   Commit `pnpm-lock.yaml` and `Cargo.lock`.
3. **Check.** `gate doctor`, then `gate standard .`. Both must pass before you build anything.
4. **Register the repository.** Add it to `packages/build-control-policy/src/ownership-repositories.json` in RightKit and its byte copy
   in `crates/rightkit-ownership/src`.
5. **Brand.** Run `/brand <code>`; put the approved palette in `assets/brand/brand.json`, then `pnpm brand:sync`. Add the real icon
   master and run `pnpm exec tauri icon <master.png>` (replaces the placeholder icons and adds `icon.icns`).
6. **Legal.** Set the app's public legal host in `legal-snapshot.config.json`, replace `legal/PRODUCT_SCHEDULE.md` and
   `legal/PRIVACY_NOTICE.md` with reviewed text, then `pnpm exec legal-snapshot` (it regenerates `legal/legal-manifest.json` and
   `src/generated/legal-contract.json`). The release legal contract refuses placeholder markers and a missing third-party notice.
7. **Pins.** Keep every `@rightkit/*` and `rightkit-*` pin exact and equal to the newest published version. When bumping an npm pin, keep the old version in `minimumReleaseAgeExclude` in `pnpm-workspace.yaml` until the install
   has rewritten `pnpm-lock.yaml`, then remove it. Each `tauri-plugin-*` crate is pinned to the same version as its npm counterpart.
8. **Engine, shell, journeys.** Domain work goes in `crates/engine` behind the contract (names in `crates/protocol`); keep the shell a
   thin host and add each plugin's permission to `capabilities/default.json`; add a journey to `journeys.toml` for every release-critical
   flow, and an entry to `switches.json` for every new environment read.
9. **Updater and release.** Replace the endpoint and `pubkey` in `src-tauri/tauri.conf.json` (the suite updater public key, copied from
   a shipped app; never generate keys). In `right-package.json` set the installer names. A public app also says so there, and is published on GitHub (`r2-upload/README.md`). Signing and notarization are provisioned: never run `az login` or browser auth.
10. **Verify the app.** Run `pnpm typecheck` & `pnpm build`. Run the Gate checks above on the exact commit. Run the declared journeys against the private entry and retain the Gate build record and evidence.

`placeholders.json` lists what an app must still replace before it can ship.

## Gate and advisories

Keep advisory exceptions in `deny.toml` & `.cargo/audit.toml` aligned with RightKit’s `ci/advisory-exceptions.json`. Record the reason & review date for any exception. Recheck advisories when a dependency changes.
