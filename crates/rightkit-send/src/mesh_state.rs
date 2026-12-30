//! The writer of the state `hub` reads: paired devices matched to local-network rows, twins bound
//! and hidden, and cards, transfers and trust rows merged, with the route picked for each device.

use std::collections::{HashMap, HashSet};
use std::net::IpAddr;

use serde_json::{Value, json};

use crate::mesh_trust::{MeshTrust, TrustHost, TwinState, record_in};
use crate::{TrustState, lock};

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
        let trust_object = object
            .entry("trust".to_string())
            .or_insert_with(|| json!({"defaultState": "ask", "devices": []}));
        if let Some(array) = trust_object
            .get_mut("devices")
            .and_then(Value::as_array_mut)
        {
            // The service's rows are the real ones; a paired device it does not list gets a row
            // that claims no sighting.
            let listed: HashSet<String> = array
                .iter()
                .filter_map(|row| row["fingerprint"].as_str())
                .map(str::to_ascii_lowercase)
                .collect();
            array.extend(
                devices
                    .iter()
                    .filter(|d| !listed.contains(&d.device_id.to_ascii_lowercase()))
                    .map(|d| {
                        json!({
                            "fingerprint": d.device_id, "label": "", "alias": d.name,
                            "model": d.platform_label, "kind": null,
                            "state": state_of(&d.device_id).as_str(), "present": true,
                            "verified": true, "proof": "key", "firstSeenMs": 0, "lastSeenMs": 0,
                            "refused": 0,
                        })
                    }),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io;
    use std::net::IpAddr;
    use std::path::PathBuf;
    use std::sync::Mutex;

    use serde_json::{Value, json};

    use super::{StateDevice, StateSources};
    use crate::mesh_host::{HostBase, LanSide};
    use crate::mesh_trust::{MeshTrust, TrustHost, TrustNames};
    use crate::{Error, FailurePhase, Transfer, TrustState, lock};

    #[derive(Default)]
    struct Lan {
        records: Mutex<Vec<(String, TrustState)>>,
    }

    impl LanSide for Lan {
        fn lan_set_trust(&self, fingerprint: &str, state: TrustState) -> bool {
            let mut records = lock(&self.records);
            records.retain(|(fp, _)| fp != fingerprint);
            records.push((fingerprint.to_string(), state));
            true
        }
        fn lan_forget_trust(&self, _: &str) -> bool {
            true
        }
        fn lan_trust_record(&self, fingerprint: &str) -> Option<TrustState> {
            lock(&self.records)
                .iter()
                .find(|(fp, _)| fp == fingerprint)
                .map(|(_, state)| *state)
        }
        fn lan_transfer(&self, _: &str) -> Option<Transfer> {
            None
        }
        fn lan_failure_phase(&self, _: &str) -> Option<Option<FailurePhase>> {
            Some(None)
        }
        fn lan_probe(&self, _: &str) -> bool {
            false
        }
        fn lan_send(
            &self,
            _: &str,
            _: Vec<String>,
            _: Option<String>,
            _: bool,
        ) -> Result<String, Error> {
            Err(Error::DeviceNotNearby)
        }
        fn lan_dismiss(&self, _: &str) {}
        fn repoint_send_request(&self, _: &str, _: &str) {}
        fn mesh_changed(&self, _: &str, _: Value) {}
        fn notice(&self, _: String) {}
    }

    struct Host {
        lan: &'static Lan,
        dir: PathBuf,
    }

    impl HostBase for Host {
        fn lan(&self) -> &'static dyn LanSide {
            self.lan
        }
        fn state_dir(&self) -> PathBuf {
            self.dir.clone()
        }
        fn log(&self, _: bool, _: &str, _: Value) {}
        fn removed(&self, _: &str, _: io::Result<()>) {}
        fn failed(&self, _: &str, _: String) {}
    }

    impl TrustHost for Host {
        fn wrote(&self, _: &str, _: io::Result<()>) {}
    }

    fn store(name: &str) -> (MeshTrust<Host>, &'static Lan, PathBuf) {
        let dir =
            std::env::temp_dir().join(format!("rightkit-send-twin-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("state folder");
        let lan: &'static Lan = Box::leak(Box::new(Lan::default()));
        let host = Host {
            lan,
            dir: dir.clone(),
        };
        let names = TrustNames {
            trust: "trust.json",
            diverged: "diverged.json",
            twins: "twins.json",
            fresh_ms: 60_000,
        };
        (MeshTrust::new(host, names), lan, dir)
    }

    /// The twin of `dev_a` after a build that sees one local row with its name and address.
    fn twin_of(trust: &MeshTrust<Host>, fingerprint: &str) -> Option<String> {
        let devices = [StateDevice {
            device_id: "dev_a".into(),
            name: "Desk".into(),
            platform_label: "Mac".into(),
        }];
        let mut state = serde_json::Map::new();
        state.insert(
            "devices".into(),
            json!([{"alias": "Desk", "fingerprint": fingerprint, "ip": "192.0.2.7"}]),
        );
        trust.append_state(
            &mut state,
            true,
            &StateSources {
                devices: &devices,
                path_of: &|_| None,
                peer_ip: &|_| "192.0.2.7".parse::<IpAddr>().ok(),
                legacy_sender: &|_| false,
                incoming: &Vec::<Value>::new,
                transfers: &Vec::<Value>::new,
            },
        );
        state["devices"]
            .as_array()?
            .iter()
            .find(|row| row["fingerprint"] == "dev_a")?["lanFingerprint"]
            .as_str()
            .map(str::to_string)
    }

    #[test]
    fn a_twin_is_bound_only_to_the_fingerprint_the_paired_device_sent() {
        let (trust, _, _) = store("sent");
        let (one, two) = ("a".repeat(64), "b".repeat(64));
        assert_eq!(twin_of(&trust, &one), None);
        trust.note_share_fingerprint("dev_a", &two);
        assert_eq!(twin_of(&trust, &one), None);
        trust.note_share_fingerprint("dev_a", &one);
        assert_eq!(twin_of(&trust, &one), Some(one.clone()));
    }

    #[test]
    fn a_binding_ends_when_the_paired_device_sends_another_fingerprint() {
        let (trust, _, _) = store("changed");
        let (one, two) = ("a".repeat(64), "b".repeat(64));
        trust.note_share_fingerprint("dev_a", &one);
        assert_eq!(twin_of(&trust, &one), Some(one.clone()));
        trust.note_share_fingerprint("dev_a", &two);
        assert_eq!(twin_of(&trust, &one), None);
        assert_eq!(twin_of(&trust, &two), Some(two.clone()));
    }

    #[test]
    fn a_stored_binding_without_a_sent_fingerprint_is_unused_and_its_allow_becomes_ask() {
        let (trust, lan, dir) = store("stored");
        let one = "a".repeat(64);
        let file = dir.join("twins.json");
        std::fs::write(&file, json!({ "dev_a": one }).to_string()).expect("stored binding");
        lan.lan_set_trust(&one, TrustState::Allow);
        trust.retire_unconfirmed_twins();
        assert_eq!(twin_of(&trust, &one), None);
        assert_eq!(lan.lan_trust_record(&one), Some(TrustState::Ask));
        assert!(!file.exists());
    }

    /// An owner's Allow for `one`, held on both sides, after the stored binding was retired.
    fn paused_allow(name: &str, one: &str) -> (MeshTrust<Host>, &'static Lan, PathBuf) {
        let (trust, lan, dir) = store(name);
        std::fs::write(dir.join("twins.json"), json!({ "dev_a": one }).to_string())
            .expect("stored binding");
        trust
            .set_trust("dev_a", TrustState::Allow)
            .expect("owner's choice");
        lan.lan_set_trust(one, TrustState::Allow);
        trust.retire_unconfirmed_twins();
        assert_eq!(lan.lan_trust_record(one), Some(TrustState::Ask));
        (trust, lan, dir)
    }

    #[test]
    fn a_paused_allow_returns_once_the_device_proves_the_same_fingerprint() {
        let one = "a".repeat(64);
        let (trust, lan, _) = paused_allow("returns", &one);
        assert_eq!(twin_of(&trust, &one), None);
        assert_eq!(lan.lan_trust_record(&one), Some(TrustState::Ask));
        trust.note_share_fingerprint("dev_a", &one);
        assert_eq!(twin_of(&trust, &one), Some(one.clone()));
        assert_eq!(lan.lan_trust_record(&one), Some(TrustState::Allow));
        lan.lan_set_trust(&one, TrustState::Ask);
        assert_eq!(twin_of(&trust, &one), Some(one.clone()));
        assert_eq!(lan.lan_trust_record(&one), Some(TrustState::Ask));
    }

    #[test]
    fn a_paused_allow_never_returns_for_another_fingerprint() {
        let (one, two) = ("a".repeat(64), "b".repeat(64));
        let (trust, lan, _) = paused_allow("another", &one);
        lan.lan_set_trust(&two, TrustState::Ask);
        trust.note_share_fingerprint("dev_a", &two);
        assert_eq!(twin_of(&trust, &two), Some(two.clone()));
        assert_eq!(lan.lan_trust_record(&two), Some(TrustState::Ask));
        assert_eq!(lan.lan_trust_record(&one), Some(TrustState::Ask));
    }

    #[test]
    fn a_choice_the_owner_makes_after_the_pause_is_kept() {
        let one = "a".repeat(64);
        let (trust, lan, _) = paused_allow("chosen", &one);
        trust.lan_trust_written(&one, TrustState::Ask);
        trust.note_share_fingerprint("dev_a", &one);
        assert_eq!(twin_of(&trust, &one), Some(one.clone()));
        assert_eq!(lan.lan_trust_record(&one), Some(TrustState::Ask));
    }

    #[test]
    fn a_trust_file_that_cannot_be_read_is_never_written_over() {
        let (trust, _, dir) = store("unread");
        let file = dir.join("trust.json");
        std::fs::write(&file, "{").expect("damaged file");
        assert!(trust.set_trust("dev_a", TrustState::Allow).is_err());
        trust.forget_trust("dev_a");
        assert_eq!(std::fs::read(&file).expect("still there"), b"{");
    }

    #[test]
    fn a_paired_device_the_service_lists_keeps_its_one_row() {
        let (trust, _, _) = store("one-row");
        let devices = ["dev_a", "dev_b"].map(|id| StateDevice {
            device_id: id.into(),
            name: id.into(),
            platform_label: "Mac".into(),
        });
        let mut state = serde_json::Map::new();
        state.insert(
            "trust".into(),
            json!({"defaultState": "ask", "devices": [
                {"fingerprint": "DEV_A", "verified": false, "lastSeenMs": 7},
            ]}),
        );
        trust.append_state(
            &mut state,
            false,
            &StateSources {
                devices: &devices,
                path_of: &|_| None,
                peer_ip: &|_| None,
                legacy_sender: &|_| false,
                incoming: &Vec::<Value>::new,
                transfers: &Vec::<Value>::new,
            },
        );
        let rows = state["trust"]["devices"].as_array().unwrap();
        let of = |id: &str| -> Vec<&Value> {
            rows.iter()
                .filter(|r| {
                    r["fingerprint"]
                        .as_str()
                        .is_some_and(|f| f.eq_ignore_ascii_case(id))
                })
                .collect()
        };
        assert_eq!(of("dev_a").len(), 1);
        assert_eq!(of("dev_a")[0]["lastSeenMs"], 7);
        assert_eq!(of("dev_a")[0]["verified"], false);
        assert_eq!(of("dev_b").len(), 1);
        assert_eq!(of("dev_b")[0]["lastSeenMs"], 0);
    }
    #[test]
    fn a_bound_twin_stands_as_its_paired_device_does() {
        use crate::Standing;
        let (trust, _, dir) = store("standing");
        let one = "a".repeat(64);
        trust.note_share_fingerprint("dev_a", &one);
        assert_eq!(twin_of(&trust, &one), Some(one.clone()));
        let paired = |answer: Option<bool>| move |_: &str| answer;

        assert_eq!(
            trust.lan_standing(&one, paired(Some(true))),
            Standing::Clear
        );
        assert_eq!(
            trust.lan_standing(&"b".repeat(64), paired(None)),
            Standing::Clear,
            "a device that is nobody's twin is left to the local-network record"
        );
        assert_eq!(
            trust.lan_standing(&one, paired(Some(false))),
            Standing::Refused
        );
        assert_eq!(trust.lan_standing(&one, paired(None)), Standing::Unknown);
        trust.set_trust("dev_a", TrustState::Deny).expect("deny");
        assert_eq!(
            trust.lan_standing(&one, paired(Some(true))),
            Standing::Refused
        );

        for file in ["trust.json", "twins.linked.json"] {
            let held = std::fs::read(dir.join(file)).expect("the file");
            std::fs::write(dir.join(file), "{").expect("damaged file");
            assert_eq!(
                trust.lan_standing(&one, paired(Some(true))),
                Standing::Unknown,
                "{file}"
            );
            std::fs::write(dir.join(file), held).expect("restored");
        }
    }

    #[test]
    fn a_removed_device_stays_refused_on_the_local_network() {
        use crate::Standing;
        let (trust, _, _) = store("removed");
        let one = "a".repeat(64);
        trust.note_share_fingerprint("dev_a", &one);
        assert_eq!(twin_of(&trust, &one), Some(one.clone()));
        let gone = |_: &str| Some(false);

        trust.unbind_lan_twin("dev_a");
        assert_eq!(trust.lan_standing(&one, gone), Standing::Refused);
        assert_eq!(
            trust.lan_standing(&one, |_| Some(true)),
            Standing::Clear,
            "paired again"
        );
        trust.lan_trust_written(&one, TrustState::Ask);
        assert_eq!(
            trust.lan_standing(&one, gone),
            Standing::Clear,
            "the owner's later choice on the local-network record is kept"
        );
    }
}
