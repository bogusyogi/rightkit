//! Desktop surfaces of `rightkit-qa`: native windows and input, the owner door, capture and focus guards.
//! Apps depend on `rightkit-qa`, which re-exports every module here.

// Modules of the lower crates, under the `crate::` paths the code here names them by.
#[cfg(feature = "credential-owner")]
use rightkit_qa_core::storage;
use rightkit_qa_core::{binary, config, control, installed, process, snapshot, util};
use rightkit_qa_media_browser::media;

/// Accessibility evidence for UI scenarios: contrast, focus indicator, role/name assertions.
pub mod a11y;
/// Run-time secret canaries and the fail-closed leak searches over files and the window.
pub mod canary;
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
/// macOS display accessibility preferences and the scroller style, read and required for QA.
pub mod display_prefs;
pub mod focus_watch;
pub mod guard;
/// Tier-2 `InApp` client for the embedded control server (`control` feature only).
#[cfg(feature = "control")]
pub mod in_app;
/// QA-only screenshot grammar, current-process capture & typed command argument readers.
#[cfg(feature = "in-app-shot")]
pub mod in_app_shot;
/// A journey session against the owner's real installed app: snapshot arming, run lock, state seeding, launch, relaunch and JS driving.
/// The display and session bus of a Linux owner-door run.
#[cfg(target_os = "linux")]
pub mod linux_session;
/// A real system drag and drop onto an app window, started outside the app (X11 XDND on Linux).
pub mod os_drop;
/// Journey helpers for native overlay windows the app reports itself: step report, hit-box and open/close waits.
pub mod overlay_qa;
pub mod owner;
pub mod owner_launch;
