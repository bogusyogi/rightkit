//! Device reference. Each task names its target device; offline devices become `waiting-device`.

use serde::{Deserialize, Serialize};

/// Vocabulary version for [`DevicePlatform`].
pub const DEVICE_PLATFORM_SCHEMA_VERSION: u32 = 1;
/// Version of the [`DeviceRef`] record.
pub const DEVICE_REF_SCHEMA_VERSION: u32 = 1;

/// Portable reference to a paired device. Local filesystem paths are never
/// part of it: The contract says local paths are not portable references.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceRef {
    pub schema_version: u32,
    /// Stable identity established by pairing. Routing and leases key on this,
    /// never on `display_name`.
    pub device_id: String,
    pub platform: DevicePlatform,
    /// Label for display only.
    pub display_name: Option<String>,
}

impl DeviceRef {
    pub(crate) fn unnamed(device_id: String, platform: DevicePlatform) -> DeviceRef {
        DeviceRef {
            schema_version: DEVICE_REF_SCHEMA_VERSION,
            device_id,
            platform,
            display_name: None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DevicePlatform {
    Mac,
    Windows,
    Linux,
    Ios,
    Android,
}

/// Version of the [`ToolTarget`] record.
pub const TOOL_TARGET_SCHEMA_VERSION: u32 = 1;
/// Version of the [`PlacementRequest`] record.
pub const PLACEMENT_REQUEST_SCHEMA_VERSION: u32 = 1;
/// Version of the [`DeviceOffer`] record.
pub const DEVICE_OFFER_SCHEMA_VERSION: u32 = 1;

/// Why a tool target or placement request is not well formed.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum PlacementError {
    #[error("a tool target is hands only: the target never starts a model run")]
    NotHandsOnly,
    #[error("a pinned placement must name a device or the origin device")]
    PinnedWithoutDevice,
    #[error("{0}")]
    Id(#[from] crate::principal::IdError),
}

/// The computer one tool call runs on. Every tool call carries one; the runner sends a signed request to
/// it, the target's gateway applies the same policy and approvals, executes and returns the result, and
/// the foreground lease is taken there. The target never starts a model run for this: `hands_only` is
/// always true and a record that says otherwise is refused by [`ToolTarget::validate`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolTarget {
    pub schema_version: u32,
    pub device: DeviceRef,
    pub hands_only: bool,
}

impl ToolTarget {
    pub fn new(device: DeviceRef) -> Self {
        Self {
            schema_version: TOOL_TARGET_SCHEMA_VERSION,
            device,
            hands_only: true,
        }
    }

    pub fn validate(&self) -> Result<(), PlacementError> {
        if !self.hands_only {
            return Err(PlacementError::NotHandsOnly);
        }
        crate::principal::check_id("device_id", &self.device.device_id)?;
        Ok(())
    }
}

/// Where a task may run. Kebab-case tag on the wire.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum Locality {
    /// Any computer that qualifies.
    Any,
    /// The computer the task came from.
    Origin,
    /// One named computer.
    Device { device_id: String },
}

/// Whether work may move between computers. Kebab-case on the wire.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Mobility {
    /// Runs only where `locality` says and waits there if that computer is off.
    Pinned,
    /// Runs on any eligible computer. Resuming it from a checkpoint elsewhere is a later release.
    Portable,
}

/// What a task needs from the computer that runs it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlacementRequest {
    pub schema_version: u32,
    pub task_id: String,
    pub scope: crate::principal::PersonScope,
    /// Capability names the computer must offer (the host's vocabulary).
    #[serde(default)]
    pub required_capabilities: Vec<String>,
    /// Grants the computer must hold for this person.
    #[serde(default)]
    pub grants: Vec<String>,
    /// Applications that must be installed.
    #[serde(default)]
    pub required_apps: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub platforms: Vec<DevicePlatform>,
    pub locality: Locality,
    pub mobility: Mobility,
}

impl PlacementRequest {
    pub fn validate(&self) -> Result<(), PlacementError> {
        crate::principal::check_id("task_id", &self.task_id)?;
        self.scope.validate()?;
        if self.mobility == Mobility::Pinned && matches!(self.locality, Locality::Any) {
            return Err(PlacementError::PinnedWithoutDevice);
        }
        if let Locality::Device { device_id } = &self.locality {
            crate::principal::check_id("device_id", device_id)?;
        }
        Ok(())
    }
}

/// What one computer reports about itself when placement is decided.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceOffer {
    pub schema_version: u32,
    pub device: DeviceRef,
    pub online: bool,
    pub always_on: bool,
    /// The computer the person is using now.
    pub in_use: bool,
    #[serde(default)]
    pub capabilities: Vec<String>,
    #[serde(default)]
    pub grants: Vec<String>,
    #[serde(default)]
    pub apps: Vec<String>,
}

/// Why no computer was chosen.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum WaitReason {
    /// No computer offered itself.
    NoDevices,
    /// The computer the work is pinned to is off.
    PinnedDeviceOffline,
    /// Computers are online but none has the capability, grant, application or platform.
    NoEligibleDevice,
}

/// The placement decision. The work waits and says so when no online computer qualifies.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "decision", rename_all = "kebab-case")]
pub enum Placement {
    Run { device_id: String },
    Wait { reason: WaitReason },
}

impl PlacementRequest {
    /// Whether `offer` qualifies: online, the capabilities, grants, applications and platform, and the locality.
    /// `origin_device_id` is the computer the task came from.
    pub fn eligible(&self, offer: &DeviceOffer, origin_device_id: &str) -> bool {
        if !offer.online {
            return false;
        }
        let local_ok = match &self.locality {
            Locality::Any => true,
            Locality::Origin => offer.device.device_id == origin_device_id,
            Locality::Device { device_id } => &offer.device.device_id == device_id,
        };
        local_ok
            && (self.platforms.is_empty() || self.platforms.contains(&offer.device.platform))
            && self
                .required_capabilities
                .iter()
                .all(|c| offer.capabilities.contains(c))
            && self.grants.iter().all(|g| offer.grants.contains(g))
            && self.required_apps.iter().all(|a| offer.apps.contains(a))
    }

    /// Placement by eligibility, not scoring: among eligible online computers the always-on one first,
    /// then the one in use, then the lower device id. Work no online computer can do waits.
    pub fn place(&self, offers: &[DeviceOffer], origin_device_id: &str) -> Placement {
        if offers.is_empty() {
            return Placement::Wait {
                reason: WaitReason::NoDevices,
            };
        }
        let best = offers
            .iter()
            .filter(|offer| self.eligible(offer, origin_device_id))
            .min_by(|a, b| {
                b.always_on
                    .cmp(&a.always_on)
                    .then(b.in_use.cmp(&a.in_use))
                    .then(a.device.device_id.cmp(&b.device.device_id))
            });
        match best {
            Some(offer) => Placement::Run {
                device_id: offer.device.device_id.clone(),
            },
            None => {
                let pinned_offline = self.mobility == Mobility::Pinned
                    && !offers.iter().any(|offer| {
                        offer.online
                            && match &self.locality {
                                Locality::Origin => offer.device.device_id == origin_device_id,
                                Locality::Device { device_id } => {
                                    &offer.device.device_id == device_id
                                }
                                Locality::Any => false,
                            }
                    });
                Placement::Wait {
                    reason: if pinned_offline {
                        WaitReason::PinnedDeviceOffline
                    } else {
                        WaitReason::NoEligibleDevice
                    },
                }
            }
        }
    }
}
