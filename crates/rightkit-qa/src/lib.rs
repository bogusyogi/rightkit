//! rightkit-qa: the Rust QA harness for Right Suite apps (macOS, Windows and Linux).
//!
//! This crate and the Node packages `@rightkit/qa` / `@rightkit/qa-chrome` are two runners
//! that coexist; neither replaces the other. This one drives native Rust, Tauri and engine
//! targets (the real macOS app, the Windows WebView2 app through its in-app control server,
//! the engine) with no Node or Python runtime. The Node packages own browser-page QA
//! (Chrome for Testing plus a CDP page driver, evidence, pane/frame/paint checks). See the
//! ownership table in this crate's README.
//!
//! Targets:
//! * engine: [`engine::EngineTarget`] drives the app engine over CLI words and the
//!   framed stdio sidecar.
//! * app UI: [`control::Control`] launches the real Tauri app hidden/backgrounded
//!   and drives it through the in-app server (`embedded`, feature `control`).
//! * Chrome: `browser` feature, through `rightkit-browser`.
//! * Android: `android::AndroidSession` (feature `android`) installs and launches the dev APK on an
//!   emulator or USB device through `adb`, records logcat by pid, and forwards the in-app control
//!   server to a loopback port.
//!
//! Scenarios are declarative TOML ([`scenario`]) run by the CLI, or plain Rust
//! integration tests wrapped by [`harness::Harness::scenario`] (tier gating, requires-skip,
//! per-scenario evidence, orphan check). Knobs reach managed (`rustright cargo`) test runs
//! through cargo features plus a [`settings::Settings`] file, never the caller's environment.
//!
//! Run kinds and evidence: a run is `functional` (the default: clicks, state and text, no
//! screenshots, no recordings) or `visual` (the audit-visual run that captures screens), see
//! [`storage::RunKind`]. Each run writes into its own directory under the managed runs root and
//! [`retention`] prunes only directories that carry the run marker.
//!
//! Validators: [`media`] (WAV stats, PNG/frame non-uniformity) and [`loudness`]
//! (BS.1770 integrated loudness, range, true peak), pure Rust except where a compressed
// On Linux the snapshot, installed-app and native-window helpers of the other two desktops read as
// unused.
#![cfg_attr(not(any(target_os = "macos", windows)), allow(dead_code))]
//! container needs a caller-supplied ffmpeg. [`mock::MockServer`] stands in for paid providers.
/// Accessibility evidence for UI scenarios: contrast, focus indicator, role/name assertions.
pub mod a11y;
/// Android journeys through `adb` (emulator or USB device). Always compiled (it needs nothing beyond
/// this crate): the snapshot of an Android app's data (`[snapshot.android]`) uses it. The `android`
/// feature is kept as an empty alias.
pub mod android;
/// A journey driver over an owner-door app: reads, presses, waits, health, stop and the first-run legal gate.
pub mod app_driver;
pub mod audio;
pub mod binary;
#[cfg(feature = "browser")]
pub mod browser;
pub mod budget;
/// Run-time secret canaries and the fail-closed leak searches over files and the window.
pub mod canary;
/// Bookkeeping of a native-overlay visual journey: settle polling, stills, frame sequences, problems and the index file.
pub mod capture_journey;
pub mod check;
/// `rightkit-qa install`, `exec` and `proc`: the commands consumer scripts call (rightkit#430).
pub mod cli_tools;
/// Pasteboard probe and restore for leak journeys (macOS; `BLOCKED` elsewhere).
pub mod clipboard;
pub mod config;
pub mod control;
#[cfg(feature = "credential-owner")]
pub mod credential_owner;
/// Native-surface capture for visual journeys: window discovery, stills, frame sequences, pointer guard and PNG statistics.
pub mod desktop_capture;
/// Delivery journeys into other apps: target matrix, case receipt, pasteboard-evidence check and (macOS) the target drivers.
pub mod desktop_delivery;
/// macOS desktop facts and input (`osascript`, pasteboard, AX reads) for journeys that deliver into other apps.
#[cfg(target_os = "macos")]
pub mod desktop_mac;
/// Windows desktop input and a full top-level window listing (tool windows included).
#[cfg(windows)]
pub mod desktop_win;
/// macOS permission-dialog evidence.
pub mod dialog;
/// macOS display accessibility preferences and the scroller style, read and required for QA.
pub mod display_prefs;
/// A test-created data folder, trusted only after the engine proves its tester identity inside it.
pub mod disposable;
/// The legacy in-app QA control server, withdrawn by ADR-0005 revision 6: an app is now driven
/// through the owner door of `rightkit-control`, which ships, and no QA build exists. This module
/// stays for an app that has not moved. It is compiled only with the explicit `control` feature,
/// which only such an app's `qa-native` feature enables, and it is never in a release:
/// `right-release` refuses to seal or upload a release or update build whose binary carries
/// `QA_CONTROL_MARKER`.
#[cfg(feature = "control")]
pub mod embedded;
pub mod engine;
/// Offset reads and line waits over a running app's event log.
pub mod event_log;
pub mod evidence;
/// Synthetic logins and their browser-export CSV.
pub mod fixtures;
pub mod focus_watch;
pub mod frametrace;
pub mod guard;
pub mod harness;
pub mod http;
/// Tier-2 `InApp` client for the embedded control server (`control` feature only).
#[cfg(feature = "control")]
pub mod in_app;
/// QA-only screenshot grammar, current-process capture & typed command argument readers.
#[cfg(feature = "in-app-shot")]
pub mod in_app_shot;
pub mod inplace;
pub mod installed;
/// Run a journey in the logged-on user's interactive session from a session-0 (SSH) process.
pub mod interactive;
pub mod journey;
/// End-to-end journeys: `journeys.toml`, adapter protocol v1 and the `rightkit.journeys.receipt/1` validator.
pub mod journeys;
/// A journey session against the owner's real installed app: snapshot arming, run lock, state seeding, launch, relaunch and JS driving.
/// The display and session bus of a Linux owner-door run.
#[cfg(target_os = "linux")]
pub mod linux_session;
pub mod live_app;
pub mod lock;
pub mod loudness;
pub mod media;
/// Play an owner's recording as an app's microphone input through a virtual loopback device.
pub mod mic;
pub mod mock;
/// Journey helpers for the RightKit onboarding frame on a live app: step probes, the per-step comparer, rail and resume helpers.
pub mod onboarding_qa;
/// A real system drag and drop onto an app window, started outside the app (X11 XDND on Linux).
pub mod os_drop;
/// Journey helpers for native overlay windows the app reports itself: step report, hit-box and open/close waits.
pub mod overlay_qa;
pub mod owner;
pub mod owner_launch;
/// The `ui_*` scenario steps on the owner door: native windows, `text` and `all` selectors, attribute filters.
pub mod owner_steps;
pub mod page;
/// Page-audit probes and helpers for visual journeys on a live app: layout measurement, footer and tooltip geometry, hover and theme helpers.
pub mod page_audit;
pub mod pass_mint;
pub mod plugin;
pub mod pool;
pub mod process;
/// An assertion log for release-claim journeys (`Proof`).
pub mod proof;
pub mod retention;
/// A tester's session through `right-ctl qa` (open, do, wait, click, type, texts, screenshot, close).
pub mod right_ctl_session;
/// `rightkit-qa run-tests`: compile test binaries in the broker, run them outside it, write one receipt.
pub mod run_tests;
pub mod scenario;
pub mod settings;
/// Signing evidence of a gate-signed QA run: parse `RIGHTKIT_QA_SIGNING_EVIDENCE` and require a launched file to hash to its signed record.
pub mod signing;
/// Snapshot and restore of the owner's real app data and credential items around a journey run (rightkit#1437).
pub mod snapshot;
/// The Android part of the snapshot: the app's private data dir through `run-as`.
pub(crate) mod snapshot_android;
/// Memory soak of running processes: idle and active phases, footprint budget, growth check (rightkit#894).
pub mod soak;
pub mod step_plugin;
pub mod steps;
pub mod storage;
pub mod suite;
pub mod supervise;
pub mod tart;
pub mod util;
/// The vault window sequences; the app passes selectors and words.
pub mod vault_screen;
pub mod worker;
pub mod worker_main;
pub mod workspace;

pub use util::{Error, Result};
