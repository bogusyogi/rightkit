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
