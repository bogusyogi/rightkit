//! Picking one nearby device from what the user typed.

/// The index of the device `to` names, by name or id. `devices` is `(name, id)`; `none_nearby` is
/// the answer when the list is empty.
pub fn choose(devices: &[(String, String)], to: &str, none_nearby: &str) -> Result<usize, String> {
    let wanted = to.to_lowercase();
    let exact: Vec<usize> = (0..devices.len())
        .filter(|&i| devices[i].0.to_lowercase() == wanted || devices[i].1.eq_ignore_ascii_case(to))
        .collect();
    if exact.len() == 1 {
        return Ok(exact[0]);
    }
    let partial: Vec<usize> = (0..devices.len())
        .filter(|&i| devices[i].0.to_lowercase().contains(&wanted))
        .collect();
    match (exact.len(), partial.len()) {
        (0, 1) => Ok(partial[0]),
        (0, 0) => {
            let names: Vec<&str> = devices.iter().map(|d| d.0.as_str()).collect();
            Err(if names.is_empty() {
                none_nearby.into()
            } else {
                format!(
                    "No nearby device called \"{to}\". Nearby: {}",
                    names.join(", ")
                )
            })
        }
        _ => {
            let pool = if exact.is_empty() { &partial } else { &exact };
            let names: Vec<&str> = pool.iter().map(|&i| devices[i].0.as_str()).collect();
            Err(format!(
                "\"{to}\" matches more than one device: {}",
                names.join(", ")
            ))
        }
    }
}

/// Why [`active_device`] named none.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoDevice {
    Unknown,
    Ambiguous,
}

/// The id of the one `active` row of a device list that `target` names, by device id or by name in
/// any case.
pub fn active_device(devices: &serde_json::Value, target: &str) -> Result<String, NoDevice> {
    let wanted = target.to_lowercase();
    let found: Vec<String> = devices
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .filter(|row| row["state"] == "active")
        .filter(|row| {
            row["deviceId"].as_str() == Some(target)
                || row["name"]
                    .as_str()
                    .is_some_and(|n| n.to_lowercase() == wanted)
        })
        .filter_map(|row| row["deviceId"].as_str().map(str::to_owned))
        .collect();
    match found.as_slice() {
        [one] => Ok(one.clone()),
        [] => Err(NoDevice::Unknown),
        _ => Err(NoDevice::Ambiguous),
    }
}

/// The host's sentences for [`listed_device`].
pub struct DeviceWords<'a> {
    pub unreachable: &'a str,
    pub unknown: &'a str,
    pub ambiguous: &'a str,
}

/// [`active_device`] over the answer of the engine's device list, `{"devices":[..]}`. A refusal is
/// its code, `engine_unreachable`, `unknown_device` or `ambiguous_device`, with the host's sentence.
pub fn listed_device<'a, E>(
    list: impl FnOnce() -> Result<serde_json::Value, E>,
    target: &str,
    words: &DeviceWords<'a>,
) -> Result<String, (&'static str, &'a str)> {
    let listed = list().map_err(|_| ("engine_unreachable", words.unreachable))?;
    active_device(&listed["devices"], target).map_err(|none| match none {
        NoDevice::Unknown => ("unknown_device", words.unknown),
        NoDevice::Ambiguous => ("ambiguous_device", words.ambiguous),
    })
}

#[cfg(test)]
mod listed_tests {
    use super::*;
    use serde_json::json;

    const WORDS: DeviceWords<'static> = DeviceWords {
        unreachable: "no answer",
        unknown: "none",
        ambiguous: "several",
    };

    fn find(target: &str) -> Result<String, (&'static str, &'static str)> {
        listed_device(
            || {
                Ok::<_, ()>(json!({ "devices": [
                    { "state": "active", "deviceId": "a", "name": "Desk" },
                    { "state": "active", "deviceId": "b", "name": "desk" },
                    { "state": "active", "deviceId": "c", "name": "Lap" },
                ] }))
            },
            target,
            &WORDS,
        )
    }

    #[test]
    fn each_lookup_failure_has_its_code() {
        assert_eq!(find("lap"), Ok("c".to_string()));
        assert_eq!(find("tv"), Err(("unknown_device", "none")));
        assert_eq!(find("desk"), Err(("ambiguous_device", "several")));
        assert_eq!(
            listed_device(|| Err(()), "lap", &WORDS),
            Err(("engine_unreachable", "no answer"))
        );
    }
}
