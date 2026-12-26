//! The host's settings, read through [`DeviceApp::setting`](crate::DeviceApp::setting) at each use.

use std::sync::atomic::{AtomicBool, Ordering};

use rightkit_mesh::devicelink::host_support;
use rightkit_mesh::devicelink::phone_service::Settings;
use serde_json::{Value, json};

use crate::log;
use crate::ports::{HostSetting, Ports};

const LISTEN_DEFAULT: bool = cfg!(target_os = "linux");

fn on(p: &Ports, key: HostSetting) -> Option<bool> {
    p.app.setting(key).and_then(|v| v.as_bool())
}

fn word(p: &Ports, key: HostSetting) -> Option<String> {
    p.app
        .setting(key)
        .as_ref()
        .and_then(Value::as_str)
        .map(str::to_string)
}

/// What the owner chose for listening, or `None` when nothing was chosen.
pub(crate) fn listen_published(p: &Ports) -> Option<bool> {
    on(p, HostSetting::Listen)
}

pub(crate) fn listen_setting(p: &Ports) -> bool {
    listen_published(p).unwrap_or(LISTEN_DEFAULT)
}

/// Whether the owner set a relay, valid or not.
pub(crate) fn relay_chosen(p: &Ports) -> bool {
    p.app.setting(HostSetting::RelayUrl).is_some()
}

pub(crate) fn relay_setting(p: &Ports) -> Option<String> {
    match host_support::admitted_relay(
        word(p, HostSetting::RelayUrl).as_deref(),
        word(p, HostSetting::RelayAdmission).as_deref(),
    ) {
        Ok(url) => url,
        Err(reason) => {
            static WARNED: AtomicBool = AtomicBool::new(false);
            if !WARNED.swap(true, Ordering::SeqCst) {
                log::warn("device.relay.refused", json!({ "reason": reason }));
            }
            None
        }
    }
}

pub(crate) fn learned_relay(p: &Ports) -> Option<String> {
    host_support::learned_relay(&p.root, relay_chosen(p))
}

pub(crate) fn keep_learned_relay(p: &Ports, relay: Option<&str>) -> Result<bool, String> {
    let kept = host_support::keep_learned_relay(&p.root, relay, relay_chosen(p))?;
    if kept {
        log::info("device.relay.learned", json!({}));
    }
    Ok(kept)
}

pub(crate) fn local_setting(p: &Ports) -> bool {
    on(p, HostSetting::Local).unwrap_or(true)
}

pub(crate) fn mailbox_setting(p: &Ports) -> Option<String> {
    match host_support::mailbox_id(word(p, HostSetting::Mailbox).as_deref()) {
        Ok(id) => id,
        Err(reason) => {
            static WARNED: AtomicBool = AtomicBool::new(false);
            if !WARNED.swap(true, Ordering::SeqCst) {
                log::warn("device.mailbox.refused", json!({ "reason": reason }));
            }
            None
        }
    }
}

/// A published flag: unset is `None`; a value that is not a flag is off, not the default.
fn flag_or_off(value: Option<Value>) -> Option<bool> {
    value.map(|v| v.as_bool().unwrap_or(false))
}

/// A published read mode: unset is `None`; anything but `allow` is `deny`, never the default.
fn read_word(value: Option<Value>) -> Option<String> {
    value.map(|v| {
        let mode = if v.as_str() == Some("allow") {
            "allow"
        } else {
            "deny"
        };
        mode.to_string()
    })
}

pub(crate) fn phone_settings(p: &Ports) -> Settings {
    Settings::from_words(
        flag_or_off(p.app.setting(HostSetting::PhoneChats)),
        read_word(p.app.setting(HostSetting::PhoneRead)).as_deref(),
        word(p, HostSetting::PhoneSend).as_deref(),
    )
}

pub(crate) fn phone_receive_enabled(p: &Ports) -> bool {
    flag_or_off(p.app.setting(HostSetting::PhoneReceive)).unwrap_or(true)
}

pub(crate) fn chat_over_link(p: &Ports) -> bool {
    on(p, HostSetting::ChatOverLink).unwrap_or(true)
}

pub(crate) fn circle_sync_on(p: &Ports) -> bool {
    on(p, HostSetting::CircleSync).unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unset_phone_setting_keeps_its_default_and_an_unreadable_one_is_strict() {
        assert_eq!(flag_or_off(None), None);
        assert_eq!(flag_or_off(Some(json!(true))), Some(true));
        assert_eq!(flag_or_off(Some(json!("yes"))), Some(false));
        assert_eq!(read_word(None), None);
        assert_eq!(read_word(Some(json!("allow"))).as_deref(), Some("allow"));
        assert_eq!(read_word(Some(json!("deny"))).as_deref(), Some("deny"));
        assert_eq!(read_word(Some(json!(5))).as_deref(), Some("deny"));
    }
}
