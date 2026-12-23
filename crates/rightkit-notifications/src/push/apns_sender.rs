//! The [`PhoneAlertSender`] that talks to Apple. The key is loaded on first use and again after
//! [`apns_key_changed`]; where it comes from and how failures are reported are the host's.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use super::{
    send_alert, ApnsConfig, ApnsEnvironment, DeviceTokenStore, Environment, HttpPushTransport,
    Outcome, PhoneAlert, PhoneAlertSender, Priority, ProviderTokenCache, PushError, PushOutcome,
    Registration,
};

static GENERATION: AtomicU64 = AtomicU64::new(0);

/// The stored key changed: every sender loads it again before its next send.
pub fn apns_key_changed() {
    GENERATION.fetch_add(1, Ordering::SeqCst);
}

pub struct ApnsKey {
    /// The `.p8` file's text.
    pub p8: String,
    pub key_id: String,
    pub team_id: String,
}

pub trait ApnsHost: Send + Sync {
    /// The stored key, none when there is none. The error is a refusal code, never key material.
    fn key(&self) -> Result<Option<ApnsKey>, String>;
    fn key_unreadable(&self, code: &str);
    fn key_unusable(&self, reason: &'static str);
    /// Said once per key state when an alert finds no usable key.
    fn not_configured(&self);
}

struct Ready {
    tokens: ProviderTokenCache,
    transport: HttpPushTransport,
}

enum Loaded {
    No,
    Missing,
    Ready(Arc<Ready>),
}

pub struct ApnsSender {
    host: Box<dyn ApnsHost>,
    topic: String,
    store: &'static dyn DeviceTokenStore,
    loaded: Mutex<(u64, Loaded)>,
    warned: AtomicBool,
    io: Mutex<()>,
}

impl ApnsSender {
    /// `topic` is the app's bundle id.
    pub fn new(
        host: Box<dyn ApnsHost>,
        topic: impl Into<String>,
        store: &'static dyn DeviceTokenStore,
    ) -> Self {
        Self {
            host,
            topic: topic.into(),
            store,
            loaded: Mutex::new((u64::MAX, Loaded::No)),
            warned: AtomicBool::new(false),
            io: Mutex::new(()),
        }
    }

    fn ready(&self) -> Option<Arc<Ready>> {
        let generation = GENERATION.load(Ordering::SeqCst);
        let mut slot = self.loaded.lock().unwrap_or_else(|e| e.into_inner());
        if slot.0 != generation || matches!(slot.1, Loaded::No) {
            self.warned.store(false, Ordering::SeqCst);
            slot.1 = match build(&*self.host) {
                Some(ready) => Loaded::Ready(Arc::new(ready)),
                None => Loaded::Missing,
            };
            slot.0 = generation;
        }
        match &slot.1 {
            Loaded::Ready(ready) => Some(ready.clone()),
            Loaded::No | Loaded::Missing => None,
        }
    }
}

fn build(host: &dyn ApnsHost) -> Option<Ready> {
    let key = match host.key() {
        Ok(Some(key)) => key,
        Ok(None) => return None,
        Err(code) => {
            host.key_unreadable(&code);
            return None;
        }
    };
    let body: String = key
        .p8
        .lines()
        .filter(|line| !line.starts_with("-----"))
        .collect();
    let der = match rightkit_crypto::base64_decode(&body) {
        Ok(der) => rightkit_crypto::Secret::new(der),
        Err(_) => {
            host.key_unusable("not_base64");
            return None;
        }
    };
    let signer = match rightkit_crypto::P256Signer::from_pkcs8(der.expose()) {
        Ok(signer) => signer,
        Err(_) => {
            host.key_unusable("not_p256");
            return None;
        }
    };
    let tokens = match ProviderTokenCache::new(signer, &key.key_id, &key.team_id) {
        Ok(tokens) => tokens,
        Err(_) => {
            host.key_unusable("ids");
            return None;
        }
    };
    let transport = match HttpPushTransport::new() {
        Ok(transport) => transport,
        Err(_) => {
            host.key_unusable("transport");
            return None;
        }
    };
    Some(Ready { tokens, transport })
}

fn now_unix() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

impl PhoneAlertSender for ApnsSender {
    fn send(&self, device_id: &str, registration: &Registration, alert: &PhoneAlert) -> Outcome {
        let Some(ready) = self.ready() else {
            if !self.warned.swap(true, Ordering::SeqCst) {
                self.host.not_configured();
            }
            return Outcome::NotConfigured;
        };
        let config = ApnsConfig {
            environment: match registration.environment {
                Environment::Development => ApnsEnvironment::Sandbox,
                Environment::Production => ApnsEnvironment::Production,
            },
            topic: self.topic.clone(),
            priority: Priority::Immediate,
        };
        let _one_at_a_time = self.io.lock().unwrap_or_else(|e| e.into_inner());
        match send_alert(
            &ready.transport,
            &ready.tokens,
            self.store,
            &config,
            device_id,
            alert,
            now_unix(),
            0,
        ) {
            Ok(PushOutcome::Delivered) => Outcome::Delivered,
            Ok(PushOutcome::Unregistered) | Err(PushError::NoDeviceToken) => Outcome::TokenGone,
            Ok(PushOutcome::Retry { .. }) => Outcome::Retry,
            Ok(PushOutcome::Rejected { status, reason }) => {
                Outcome::Rejected(reason.unwrap_or_else(|| status.to_string()))
            }
            Err(_) => Outcome::Rejected("push_error".to_string()),
        }
    }
}
