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
