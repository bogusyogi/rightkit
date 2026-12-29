//! Recovery and observation helpers. Desktop QA runs through the shared Go runner.
#![cfg_attr(not(any(target_os = "macos", windows)), allow(dead_code))]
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
pub mod check;
pub mod config;
pub mod control;
#[cfg(feature = "credential-owner")]
pub mod credential_owner;
/// Native-surface capture for visual journeys: window discovery, stills, frame sequences, pointer guard and PNG statistics.
pub mod desktop_capture;
/// macOS desktop facts and input (`osascript`, AX reads) for journeys that deliver into other apps.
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
pub mod evidence;
/// Synthetic logins and their browser-export CSV.
pub mod fixtures;
pub mod focus_watch;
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
/// A test run's read-only use of the owner's real model store: proof it did not change, private copies, an isolated suite.
pub mod model_store;
/// A real system drag and drop onto an app window, started outside the app (X11 XDND on Linux).
pub mod os_drop;
/// Journey helpers for native overlay windows the app reports itself: step report, hit-box and open/close waits.
pub mod overlay_qa;
pub mod owner;
pub mod owner_launch;
/// The `ui_*` scenario steps on the owner door: native windows, `text` and `all` selectors, attribute filters.
pub mod owner_steps;
pub mod page;
/// Methods of `Control` that drive the page: polled waits, Tauri commands, shell engine calls and labelled form controls.
mod page_drive;
pub mod plugin;
pub mod pool;
pub mod process;
pub mod retention;
pub mod scenario;
pub mod settings;
/// `Control::click_settled`: a click that waits for stillness and checks nothing covers the target.
mod settled_click;
/// Signing evidence of a gate-signed QA run: parse `RIGHTKIT_QA_SIGNING_EVIDENCE` and require a launched file to hash to its signed record.
pub mod signing;
/// Snapshot and restore of the owner's real app data and credential items around a journey run (rightkit#1437).
pub mod snapshot;
/// The Android part of the snapshot: the app's private data dir through `run-as`.
pub(crate) mod snapshot_android;
pub mod steps;
pub mod storage;
pub mod util;
/// The vault window sequences; the app passes selectors and words.
pub mod vault_screen;
pub mod worker;
pub mod workspace;

pub use util::{Error, Result};
