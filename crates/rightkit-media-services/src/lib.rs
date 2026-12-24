//! Service hub core: the registry of embedded services, their lifecycle with hard caps
//! and deadline eviction, and the one owner of "who may play" across embedded services and the
//! native player. Pure: surface work is the host's ([`ServiceHost`]), time is passed in.

pub mod hub;
pub mod registry;

pub use hub::{
    CLOSE_RETRY, Hub, HubState, MAX_BACKGROUND_AUDIO, Opened, ServiceHost, ServiceInfo,
    ServiceState, Status, recordable,
};
pub use registry::{
    Backend, Background, Defaults, ExclusiveAudio, Kind, NavigationPolicy, Registry, Service,
};
