//! The parameters of the device changes an owner's page asks the engine for. A field the page left
//! out is not sent.

use serde_json::{Value, json};

/// `device.role.set`.
pub fn role_set_params(device_id: &str, role: &str, pin: Option<&str>) -> Value {
    let mut params = json!({ "deviceId": device_id, "role": role });
    if let Some(pin) = pin {
        params["pin"] = json!(pin);
    }
    params
}

/// `device.phone.access.set` for what a phone may read and send.
pub fn phone_access_params(device_id: &str, read: Option<&str>, send: Option<&str>) -> Value {
    let mut params = json!({ "deviceId": device_id });
    if let Some(read) = read {
        params["read"] = json!(read);
    }
    if let Some(send) = send {
        params["send"] = json!(send);
    }
    params
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_the_page_sent_is_in_the_request() {
        assert_eq!(
            role_set_params("d", "server", None),
            json!({ "deviceId": "d", "role": "server" })
        );
        assert_eq!(
            role_set_params("d", "server", Some("1234")),
            json!({ "deviceId": "d", "role": "server", "pin": "1234" })
        );
        assert_eq!(
            phone_access_params("d", None, None),
            json!({ "deviceId": "d" })
        );
        assert_eq!(
            phone_access_params("d", Some("all"), None),
            json!({ "deviceId": "d", "read": "all" })
        );
        assert_eq!(
            phone_access_params("d", None, Some("off")),
            json!({ "deviceId": "d", "send": "off" })
        );
    }
}
