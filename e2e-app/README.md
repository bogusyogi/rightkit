# RightKit all-packages e2e app (rke2e)

RightKit's own end-to-end app: it depends on **every** RightKit crate (69, from source by path, `crates/engine/Cargo.toml`) and **every**
npm package (26, `link:` to `packages/*`, `package.json`), so a change is exercised together with everything else before any product
app sees it. `crates/engine/src/probes/` holds one real probe per crate (`rke2e-engine probe list | probe run --input '{"name": ...}' |
probe all`): each does its crate's actual work on the run's isolated data and reports what it observed; a probe that cannot run here
fails with what it needs, it is never skipped. `tests/scenarios/engine-blackbox.scenario.toml` runs `probe all` under rightkit-qa.
How the crates and packages connect is mapped in `docs/map/` (RIGHTKIT-MAP.md, rightkit-map.html).

It started as a copy of `desktop-app-template`; the template sections below still describe the shell, engine and release shape.

# Desktop app template (Rust + Tauri + React)

The starting point of a Right Suite desktop app: a small, buildable skeleton of the pattern the mature apps share
(ScrapeRight is the reference). It carries **no product behaviour and no real brand**, and it never copies shared code:
every RightKit capability it uses is an exact pin from the published set (`ci/published-versions.json` `registry`), and the app
declares the whole desktop mandatory set (`scripts/ownership/mandatory-set.json`, profile `desktop`) from its first commit.

## What is in it

| Area | Files | What it does |
|---|---|---|
| Frontend | `src/`, `vite.config.ts`, `index.html` | `@rightkit/react-shell` `AppShell` (titlebar, caption controls, layout), `@rightkit/platform-ui`, `@rightkit/logs` renderer events, `@rightkit/app-update` update tiers, `@rightkit/tauri` + `@rightkit/tauri-shell` host adapters, `@rightkit/theme` brand tokens; first run (`src/Setup.tsx`: `@rightkit/onboarding`, `@rightkit/legal-ui`, `@rightkit/legal`), Settings (`@rightkit/settings-ui`), licence (`@rightkit/license`), all over the shell's host services (`src/lib/services.ts`) |
| Shell (host) | `src-tauri/` | `rightkit-tauri-shell` hosts the window (hardened webview, window state, single instance, tray and menu hooks, renderer log commands) and registers the settings, legal-receipt and licence services under one caller policy (`src/services.rs`); `rightkit-device` keeps the device identity in the OS credential store; `rightkit-crash` installs the process hook first |
| Supervisor | `src-tauri/src/lib.rs` (`engine_config`, `engine_call`) | `rightkit-job-queue` `EngineSupervisor` owns the engine sidecar: restart budget, per-call deadline, no replay of a timed-out call |
| Engine + CLI | `crates/engine`, `crates/protocol` | the engine serves the `rightkit-job-queue` contract (one command table for `--stdio` frames and the one-shot CLI); `rke2e-protocol` holds the app id, method names and the data root |
| Legal | `legal/`, `legal-snapshot.config.json`, `src/generated/legal-contract.json` | the six legal documents, the generated manifest and acceptance contract, passing the release legal contract (M12, M14) |
| QA | `rightkit-qa.toml`, `journeys.toml`, `tests/scenarios/`, `src-tauri/tests/` | declared user journeys run against the real built app on isolated data (M20, M25); every Rust test is tagged `// rk-test: pure` or `contract` |
| Switches | `switches.json` | the release switch inventory (M23): every environment read in the sources, with the build feature that compiles it out |
| Gate | `prepare` and `check` scripts | `pnpm install` retires the git hooks an earlier release wrote and registers the agent hook (A-16); no git hook runs a gate; `pnpm check` runs the offline app rules on demand |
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
| M20 | `rightkit-qa`, `@rightkit/qa`, `@rightkit/qa-chrome` | wired (`qa-native` feature, journeys) |
| M10 | `rightkit-app-settings`, `@rightkit/settings-ui` | wired: the settings document under the data root behind the shell's `rightkit_settings_*` commands (`src-tauri/src/services.rs`), the Settings view (`src/App.tsx`) |
| M14 | `@rightkit/legal`, `@rightkit/legal-ui`, `@rightkit/onboarding` | wired: the first-run agreement gate (`src/Setup.tsx`) records the acceptance in the shell's native legal receipt, which checks it against the generated manifest and contract compiled into the shell and stamps the time itself |
| M12, M13 | `rightkit-license`, `@rightkit/license` | wired: the native licence client behind the `rightkit_license_*` commands, the onboarding licence step and the Settings licence section. Disabled (`mode: disabled`, no network) until the app sets `LICENSE` in `src-tauri/src/services.rs` to its registered appKey, host and public key (bogusyogi/rightkit#272) |
| M17 | `rightkit-http` | wired: `AppHttp`, the app's first-party client pinned to the licence host (HTTPS only); none while licensing is disabled |
| M9 | `rightkit-db` | **declared only** (the engine opens no database yet) |
| M22 | `rightkit-agent-tools` | wired: the engine's CLI contract, `rke2e-engine contract` (every tool with its effect and approval; `crates/engine/src/main.rs`), role `host` in `rightkit-mandatory.json` |

Journeys J-002 and J-003 drive the first run (gate, receipt, settings, licence status, relaunch) in the real app; the shell's
`services` tests hold the receipt, settings and HTTP rules without a window.

## Who supervises, who hosts

- **`rightkit-job-queue` supervises the engine.** `EngineSupervisor` owns the `rke2e-engine` child: it boots it at setup, restarts
  it on demand within 5 per minute, and bounds each call with a deadline. A call that outlives its deadline kills the engine and
  fails; it is never replayed, because the command may already have run.
- **`rightkit-tauri-shell` hosts the window.** `Shell::builder("rke2e").plugin()` goes first, so single-instance arbitration runs
  before any other plugin. Commands are registered through `rightkit_tauri_shell::handler![...]`, which adds the shell's own.

## Data root

`rke2e_protocol::app_data_root()` is the one data root for the shell and the engine. It goes through `rightkit_daemon::mode`:
every build resolves the product directory from the account database and nothing in the environment can move it. QA runs on that
real data under rightkit-qa's snapshot and restore (`[snapshot]` in `rightkit-qa.toml`). The shell keeps window state under `shell/`, logs under `logs/` and
crash reports under `crashes/`; the engine keeps its own files beside them. The shell passes no app-specific variable to the engine.

## QA, journeys and what never ships

- `journeys.toml` declares the app's proof: J-001 (the engine answers its command table as a sidecar and as a CLI) and J-002 (the app
  launches hidden, supervises its engine and answers the doctor call from the window). `pnpm test:e2e` builds the frontend and runs
  `rightkit-qa journeys run`.
- The QA build is the `qa-native` feature of `src-tauri` (control server, `RKE2E_ENGINE_BIN`) of
  `src-tauri`. It is off by default, `right-package` refuses a program that carries them, and
  `switches.json` records that the environment reads exist only behind `qa-native`. A new environment read needs an entry there.
- Rust tests must be tagged (`// rk-test: pure` for logic with no process, `contract` for a real child process behind a contract); a
  test never launches the app itself. `journeys.toml` `[tests] untagged_baseline = 0`.
- There is no Node UI harness and no in-page IPC mock.

## Create a new app

Start from `desktop-app-template`, not from this sample.
