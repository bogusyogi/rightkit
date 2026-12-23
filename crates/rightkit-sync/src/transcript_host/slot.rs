//! The one [`TranscriptSync`] of a process, built on first use. A host that declares it as a
//! `static` gets the answers for a sync that could not be built: every reader fails closed (no
//! scope, epoch 0, no recovery consent), every write returns [`NOT_CONFIGURED`] and every wake
//! does nothing. The build runs once; its refusal is logged once as `cloud_sync_config_invalid`.

use std::sync::{Arc, OnceLock};

use super::TranscriptSync;
use crate::{RecoveryConsent, ReplayReceipt};

pub const NOT_CONFIGURED: &str = "cloud sync is not configured";

pub struct TranscriptSyncSlot {
    build: fn() -> Result<Arc<TranscriptSync>, String>,
    event_sink: fn(&str, &str),
    sync: OnceLock<Result<Arc<TranscriptSync>, String>>,
    downloads: OnceLock<Box<dyn Fn(u32) + Send + Sync>>,
}

impl TranscriptSyncSlot {
    pub const fn new(
        build: fn() -> Result<Arc<TranscriptSync>, String>,
        event_sink: fn(&str, &str),
    ) -> Self {
        Self {
            build,
            event_sink,
            sync: OnceLock::new(),
            downloads: OnceLock::new(),
        }
    }

    pub fn get(&self) -> Result<&Arc<TranscriptSync>, &'static str> {
        self.sync
            .get_or_init(|| {
                (self.build)().inspect_err(|reason| {
                    (self.event_sink)("cloud_sync_config_invalid", reason);
                })
            })
            .as_ref()
            .map_err(|_| NOT_CONFIGURED)
    }

    /// Installs the download notifier, then starts the coordinator. The first notifier stays.
    pub fn start(&self, notify: impl Fn(u32) + Send + Sync + 'static) {
        if self.downloads.set(Box::new(notify)).is_err() {
            (self.event_sink)(
                "cloud_sync_notifier_already_installed",
                "start called again; the first download notifier stays",
            );
        }
        if let Ok(sync) = self.get() {
            sync.start();
        }
    }

    /// For [`super::TranscriptHost::downloaded`]. Never builds the sync.
    pub fn downloaded(&self, count: u32) {
        if let Some(notify) = self.downloads.get() {
            notify(count);
        }
    }

    pub fn authorized_scope(&self) -> Option<String> {
        self.get().ok().and_then(|sync| sync.authorized_scope())
    }

    pub fn consent_generation(&self) -> u64 {
        self.get().map_or(0, |sync| sync.consent_generation())
    }

    pub fn recovery_consent(&self) -> Option<RecoveryConsent> {
        self.get().ok().and_then(|sync| sync.recovery_consent())
    }

    pub fn commit_recovery_if_authorized(
        &self,
        receipt: &ReplayReceipt,
        consent: &RecoveryConsent,
        commit: &mut dyn FnMut() -> Result<(), String>,
    ) -> Result<bool, String> {
        self.get()
            .map_err(|error| error.to_string())?
            .commit_recovery_if_authorized(receipt, consent, commit)
    }

    pub fn enqueue_deleted_ids(&self, ids: &[String]) -> Result<(), String> {
        self.get().map_err(str::to_string)?.enqueue_deleted_ids(ids)
    }

    pub fn notify_local_change(&self) {
        if let Ok(sync) = self.get() {
            sync.notify_local_change();
        }
    }

    pub fn notify_remote_change(&self) {
        if let Ok(sync) = self.get() {
            sync.notify_remote_change();
        }
    }

    pub fn wake(&self) {
        if let Ok(sync) = self.get() {
            sync.wake();
        }
    }
}
