//! Recovery and observation helpers. Desktop QA runs through the shared Go runner.
#![cfg_attr(not(any(target_os = "macos", windows)), allow(dead_code))]
/// Android journeys through `adb` (emulator or USB device). Always compiled (it needs nothing beyond
/// this crate): the snapshot of an Android app's data (`[snapshot.android]`) uses it. The `android`
/// feature is kept as an empty alias.
pub use rightkit_qa_core::android;
/// Accessibility evidence for UI scenarios: contrast, focus indicator, role/name assertions.
pub use rightkit_qa_desktop::a11y;
/// A journey driver over an owner-door app: reads, presses, waits, health, stop and the first-run legal gate.
pub mod app_driver;
pub use rightkit_qa_core::binary;
pub use rightkit_qa_media_browser::audio;
#[cfg(feature = "browser")]
pub use rightkit_qa_media_browser::browser;
pub mod budget;
pub use rightkit_qa_core::check;
pub use rightkit_qa_core::config;
pub use rightkit_qa_core::control;
/// macOS permission-dialog evidence.
pub use rightkit_qa_core::dialog;
/// Run-time secret canaries and the fail-closed leak searches over files and the window.
pub use rightkit_qa_desktop::canary;
#[cfg(feature = "credential-owner")]
pub use rightkit_qa_desktop::credential_owner;
/// Native-surface capture for visual journeys: window discovery, stills, frame sequences, pointer guard and PNG statistics.
pub use rightkit_qa_desktop::desktop_capture;
/// macOS desktop facts and input (`osascript`, AX reads) for journeys that deliver into other apps.
#[cfg(target_os = "macos")]
pub use rightkit_qa_desktop::desktop_mac;
/// Windows desktop input and a full top-level window listing (tool windows included).
#[cfg(windows)]
pub use rightkit_qa_desktop::desktop_win;
/// macOS display accessibility preferences and the scroller style, read and required for QA.
pub use rightkit_qa_desktop::display_prefs;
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
pub use rightkit_qa_core::evidence;
/// Synthetic logins and their browser-export CSV.
pub mod fixtures;
pub use rightkit_qa_desktop::focus_watch;
pub use rightkit_qa_desktop::guard;
pub mod harness;
pub use rightkit_qa_core::http;
pub use rightkit_qa_core::inplace;
pub use rightkit_qa_core::installed;
/// Tier-2 `InApp` client for the embedded control server (`control` feature only).
#[cfg(feature = "control")]
pub use rightkit_qa_desktop::in_app;
/// QA-only screenshot grammar, current-process capture & typed command argument readers.
#[cfg(feature = "in-app-shot")]
pub use rightkit_qa_desktop::in_app_shot;
/// A journey session against the owner's real installed app: snapshot arming, run lock, state seeding, launch, relaunch and JS driving.
/// The display and session bus of a Linux owner-door run.
#[cfg(target_os = "linux")]
pub use rightkit_qa_desktop::linux_session;
pub mod live_app;
pub use rightkit_qa_core::lock;
pub use rightkit_qa_media_browser::loudness;
pub use rightkit_qa_media_browser::media;
/// Play an owner's recording as an app's microphone input through a virtual loopback device.
pub use rightkit_qa_media_browser::mic;
pub mod mock;
/// A test run's read-only use of the owner's real model store: proof it did not change, private copies, an isolated suite.
pub mod model_store;
/// A real system drag and drop onto an app window, started outside the app (X11 XDND on Linux).
pub use rightkit_qa_desktop::os_drop;
/// Journey helpers for native overlay windows the app reports itself: step report, hit-box and open/close waits.
pub use rightkit_qa_desktop::overlay_qa;
pub use rightkit_qa_desktop::owner;
pub use rightkit_qa_desktop::owner_launch;
/// The `ui_*` scenario steps on the owner door: native windows, `text` and `all` selectors, attribute filters.
pub mod owner_steps;
pub use rightkit_qa_core::page;
pub mod plugin;
pub use rightkit_qa_core::plugin_spec;
pub mod pool;
pub use rightkit_qa_core::process;
pub use rightkit_qa_core::retention;
pub mod scenario;
pub use rightkit_qa_core::settings;
/// Signing evidence of a gate-signed QA run: parse `RIGHTKIT_QA_SIGNING_EVIDENCE` and require a launched file to hash to its signed record.
pub mod signing;
/// Snapshot and restore of the owner's real app data and credential items around a journey run (rightkit#1437).
pub use rightkit_qa_core::snapshot;
pub mod steps;
pub use rightkit_qa_core::storage;
pub use rightkit_qa_core::util;
/// The vault window sequences; the app passes selectors and words.
pub mod vault_screen;
pub use rightkit_qa_core::worker;
pub use rightkit_qa_core::workspace;

pub use util::{Error, Result};
