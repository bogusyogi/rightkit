//! The writer of the state `hub` reads: paired devices matched to local-network rows, twins bound
//! and hidden, and cards, transfers and trust rows merged, with the route picked for each device.

use std::collections::{HashMap, HashSet};
use std::net::IpAddr;

use serde_json::{Value, json};

use crate::mesh_trust::{MeshTrust, TrustHost, TwinState, record_in};
use crate::{TrustState, lock, now_ms};

/// A paired device as the state shows it.
#[derive(Clone, Debug)]
pub struct StateDevice {
    pub device_id: String,
    pub name: String,
    /// The platform's display name, in the host's words.
    pub platform_label: String,
}

/// The rows only the host knows, asked for in the order the state is built.
pub struct StateSources<'a> {
    pub devices: &'a [StateDevice],
    pub path_of: &'a dyn Fn(&str) -> Option<&'static str>,
    pub peer_ip: &'a dyn Fn(&str) -> Option<IpAddr>,
    pub legacy_sender: &'a dyn Fn(&str) -> bool,
    pub incoming: &'a dyn Fn() -> Vec<Value>,
    pub transfers: &'a dyn Fn() -> Vec<Value>,
}

fn list_of<'a>(object: &'a mut serde_json::Map<String, Value>, key: &str) -> &'a mut Vec<Value> {
    let entry = object.entry(key.to_string()).or_insert_with(|| json!([]));
    if !entry.is_array() {
        *entry = json!([]);
    }
    match entry {
        Value::Array(items) => items,
        _ => unreachable!("the entry was just made an array"),
    }
}

fn match_name(name: &str) -> String {
    let lower = name.trim().to_lowercase();
    let host = lower.strip_suffix(".local").unwrap_or(&lower);
    host.chars().filter(|c| c.is_alphanumeric()).collect()
}

impl<H: TrustHost> MeshTrust<H> {
    /// Adds the paired devices to the local-network state in `object`. With `apply`, new twins are
    /// bound and trust is mirrored; without it nothing is written.
    pub fn append_state(
        &self,
        object: &mut serde_json::Map<String, Value>,
        apply: bool,
        rows: &StateSources<'_>,
    ) {
        let devices = rows.devices;
        let trust = self.load_trust();
        let mesh_record = |id: &str| record_in(&trust, id);
        let state_of = |id: &str| mesh_record(id).unwrap_or(TrustState::Ask);
        let lan_rows: Vec<(String, String, String, String)> = list_of(object, "devices")
            .iter()
            .map(|row| {
                (
                    match_name(row["alias"].as_str().unwrap_or("")),
                    row["fingerprint"]
                        .as_str()
                        .unwrap_or("")
                        .to_ascii_lowercase(),
                    row["ip"].as_str().unwrap_or("").to_string(),
                    row["state"].as_str().unwrap_or("").to_string(),
                )
            })
            .collect();
        let lan_seen: HashMap<String, u64> = object
            .get("trust")
            .and_then(|t| t.get("devices"))
            .and_then(Value::as_array)
            .map(|entries| {
                entries
                    .iter()
                    .filter_map(|e| {
                        Some((
                            e["fingerprint"].as_str()?.to_ascii_lowercase(),
                            e["lastSeenMs"].as_u64()?,
                        ))
                    })
                    .collect()
            })
            .unwrap_or_default();
        let mut bindings = {
            let _guard = lock(&self.bindings);
            self.load_lan_bindings()
        };
        let mut twins: HashMap<String, TwinState> = HashMap::new();
        let mut hidden: HashSet<String> = HashSet::new();
        for d in devices {
            let name = match_name(&d.name);
            let named: Vec<&(String, String, String, String)> = if name.is_empty() {
                Vec::new()
            } else {
                lan_rows.iter().filter(|r| r.0 == name).collect()
            };
            if let Some(bound) = bindings.get(&d.device_id).cloned() {
                for row in &named {
                    if apply && row.1 != bound {
                        self.lan_twin_refused(&d.device_id, "fingerprint_changed");
                    }
                }
                let present = lan_rows.iter().any(|r| r.1 == bound);
                twins.insert(
                    d.device_id.clone(),
                    TwinState {
                        fp: Some(bound.clone()),
                        bound: true,
                        seen_ms: if present {
                            lan_seen.get(&bound).copied()
                        } else {
                            None
                        },
                    },
                );
                if present {
                    if apply {
                        self.mirror_trust(&d.device_id, &bound, mesh_record(&d.device_id));
                    }
                    hidden.insert(bound);
                }
                continue;
            }
            match named.as_slice() {
                [] => {}
                [one] => {
                    let lan_ip = one.2.parse::<std::net::IpAddr>().ok();
                    let taken = bindings.values().any(|f| *f == one.1);
                    if !apply {
                    } else if let (false, false, Some(ip)) = (taken, one.1.is_empty(), lan_ip) {
                        if self.bind_lan_twin(
                            || (rows.peer_ip)(&d.device_id),
                            &d.device_id,
                            &one.1,
                            ip,
                        ) {
                            bindings.insert(d.device_id.clone(), one.1.clone());
                            twins.insert(
                                d.device_id.clone(),
                                TwinState {
                                    fp: Some(one.1.clone()),
                                    bound: true,
                                    seen_ms: lan_seen.get(&one.1).copied(),
                                },
                            );
                            self.mirror_trust(&d.device_id, &one.1, mesh_record(&d.device_id));
                            hidden.insert(one.1.clone());
                        }
                    } else if taken {
                        self.lan_twin_refused(&d.device_id, "fingerprint_taken");
                    } else {
                        self.lan_twin_refused(&d.device_id, "ip_unverified");
                    }
                }
                _ => {
                    if apply {
                        self.lan_twin_refused(&d.device_id, "ambiguous");
                    }
                }
            }
        }
        if apply {
            let current = {
                let _guard = lock(&self.bindings);
                self.load_lan_bindings()
            };
            twins.retain(|id, twin| current.get(id) == twin.fp.as_ref());
        }
        list_of(object, "devices").retain(|row| {
            !hidden.contains(
                &row["fingerprint"]
                    .as_str()
                    .unwrap_or("")
                    .to_ascii_lowercase(),
            )
        });
        let peers: Vec<Value> = devices
            .iter()
            .map(|d| {
                let fresh = twins
                    .get(&d.device_id)
                    .is_some_and(|t| self.fresh_fp(t).is_some());
                let path = if fresh {
                    Some("nearby")
                } else {
                    (rows.path_of)(&d.device_id)
                };
                json!({
                    "fingerprint": d.device_id, "alias": d.name, "deviceModel": d.platform_label,
                    "deviceType": null, "ip": "", "port": 0, "protocol": "mesh",
                    "state": state_of(&d.device_id).as_str(),
                    "lanFingerprint": twins.get(&d.device_id).and_then(|t| t.fp.as_ref()),
                    "path": path,
                    "route": if fresh { "lan" } else { "mesh" },
                    "legacySender": (rows.legacy_sender)(&d.device_id),
                    "trustDiverged": self.is_diverged(&d.device_id),
                })
            })
            .collect();
        if apply {
            *lock(&self.twins) = Some(twins);
        }
        list_of(object, "devices").extend(peers);
        list_of(object, "incoming").extend((rows.incoming)());
        list_of(object, "transfers").extend((rows.transfers)());
        let known: HashSet<String> = devices.iter().map(|d| d.device_id.clone()).collect();
        let trust_rows: Vec<Value> = devices
            .iter()
            .map(|d| {
                json!({
                    "fingerprint": d.device_id, "label": "", "alias": d.name, "model": d.platform_label,
                    "kind": null, "state": state_of(&d.device_id).as_str(), "present": known.contains(&d.device_id),
                    "verified": true, "proof": "key", "firstSeenMs": 0, "lastSeenMs": now_ms(), "refused": 0,
                })
            })
            .collect();
        let trust_object = object
            .entry("trust".to_string())
            .or_insert_with(|| json!({"defaultState": "ask", "devices": []}));
        if let Some(array) = trust_object
            .get_mut("devices")
            .and_then(Value::as_array_mut)
        {
            array.extend(trust_rows);
        }
    }
}
