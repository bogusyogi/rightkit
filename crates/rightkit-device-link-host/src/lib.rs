//! The host of a device link: one computer's pairing, paired devices, device circle, mesh, phone
//! door, mailbox and relay admission, as one service that an app starts, calls and stops.
//!
//! The app supplies names, words, settings and its own work through [`DeviceHostInit`]. The host
//! decides who may ask for what: every answer to a paired device passes its checks first.

mod browser_ops;
mod circle_records;
mod circle_revoke;
mod consts;
mod delivery;
mod devices;
mod doors;
mod engine_calls;
mod error;
mod google_carry;
mod guests;
mod inbound;
mod joining;
#[cfg(test)]
mod listed_real_tests;
mod live;
mod log;
mod mesh_life;
mod owner_ops;
mod pairing;
mod peer_calls;
mod peer_rules;
mod phone_door;
mod ports;
mod relay_access;
mod relay_admission;
mod run;
mod runs;
mod settings;
mod share_link;
mod shared;
mod util;

pub use consts::{METHODS, TOPICS};
pub use devices::{circle_root, take_circle_lock};
pub use engine_calls::{call_unlabelled, circle_devices};
pub use error::HostError;
pub use live::LiveMesh;
pub use log::HostLog;
pub use peer_rules::{DutyRequest, duty_request, kind_rule, phone_receive_on};
pub use ports::{
    DeviceApp, DeviceHostInit, HostNames, HostSetting, MailPort, MailRun, OwnerServices,
    PeerFeature, PeerWork, RunVia, Say, SharePort,
};
pub use run::{DeviceLinkHost, needs_owner_ui};
