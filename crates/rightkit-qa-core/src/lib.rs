//! Base of `rightkit-qa`: config, control client, snapshot and restore, run storage and process ownership.
//! Apps depend on `rightkit-qa`, which re-exports every module here.

/// Android journeys through `adb` (emulator or USB device). Always compiled (it needs nothing beyond
/// this crate): the snapshot of an Android app's data (`[snapshot.android]`) uses it. The `android`
/// feature is kept as an empty alias.
pub mod android;
pub mod binary;
pub mod check;
pub mod config;
pub mod control;
/// macOS permission-dialog evidence.
pub mod dialog;
pub mod evidence;
pub mod http;
pub mod inplace;
pub mod installed;
pub mod lock;
pub mod page;
/// Methods of `Control` that drive the page: polled waits, Tauri commands, shell engine calls and labelled form controls.
mod page_drive;
pub mod plugin_spec;
pub mod process;
pub mod retention;
pub mod settings;
/// `Control::click_settled`: a click that waits for stillness and checks nothing covers the target.
mod settled_click;
/// Snapshot and restore of the owner's real app data and credential items around a journey run (rightkit#1437).
pub mod snapshot;
/// The Android part of the snapshot: the app's private data dir through `run-as`.
mod snapshot_android;
pub mod storage;
pub mod util;
pub mod worker;
pub mod workspace;

pub use util::{Error, Result};
