//! What each computer of the circle offers for a placement decision
//! (`PlacementRequest::place`).

use std::collections::BTreeSet;

use rightkit_agent_task_contract::DeviceOffer;
use rightkit_agent_task_contract::device::DEVICE_OFFER_SCHEMA_VERSION;

use crate::circle_outbox::pushable;
use crate::{DeviceRef, MemberRole, Registry};

/// What the transport knows of one paired device now.
#[derive(Default)]
pub struct Reach {
    pub live: bool,
    pub capabilities: Vec<String>,
}

/// This computer first, in use and holding the grants asked for, then every paired computer that
/// is not a guest. `reach` is asked with the device's public key (hex).
pub fn offers(
    registry: &Registry,
    own: DeviceRef,
    own_always_on: bool,
    own_grants: Vec<String>,
    up: &BTreeSet<String>,
    reach: impl Fn(&str) -> Reach,
) -> Vec<DeviceOffer> {
    let mut offers = vec![DeviceOffer {
        schema_version: DEVICE_OFFER_SCHEMA_VERSION,
        device: own,
        online: true,
        always_on: own_always_on,
        in_use: true,
        capabilities: Vec::new(),
        grants: own_grants,
        apps: Vec::new(),
    }];
    for record in registry
        .devices
        .iter()
        .filter(|d| d.is_active() && !d.is_guest() && pushable(d))
    {
        let reach = reach(&record.public_key);
        offers.push(DeviceOffer {
            schema_version: DEVICE_OFFER_SCHEMA_VERSION,
            device: record.device.clone(),
            online: reach.live || up.contains(&record.device.device_id),
            always_on: record.member_role() == MemberRole::Server,
            in_use: false,
            capabilities: reach.capabilities,
            grants: record
                .grants
                .iter()
                .filter_map(|g| serde_json::to_value(g).ok())
                .filter_map(|g| g.as_str().map(str::to_string))
                .collect(),
            apps: Vec::new(),
        });
    }
    offers
}
