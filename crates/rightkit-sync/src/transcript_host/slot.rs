//! The one [`TranscriptSync`] of a process, built on first use. A host that declares it as a
//! `static` gets the answers for a sync that could not be built: every reader fails closed (no
//! scope, epoch 0, no recovery consent), every write returns [`NOT_CONFIGURED`] and every wake
//! does nothing. The build runs once; its refusal is logged once as `cloud_sync_config_invalid`.

use std::sync::{Arc, OnceLock};

use super::renderer_status::delete_everywhere_for_renderer;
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

    /// [`delete_everywhere_for_renderer`] over the process sync. A sync that could not be built
    /// answers as one that is off: `sync_off_message`.
    pub async fn delete_everywhere_for_renderer(
        &self,
        sync_off_message: &str,
    ) -> Result<u32, String> {
        match self.get() {
            Ok(sync) => delete_everywhere_for_renderer(sync, sync_off_message).await,
            Err(_) => Err(sync_off_message.to_string()),
        }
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    static EVENTS: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());

    fn record(event: &str, detail: &str) {
        EVENTS
            .lock()
            .unwrap()
            .push((event.to_string(), detail.to_string()));
    }

    fn refused() -> Result<Arc<TranscriptSync>, String> {
        Err("no helper".to_string())
    }

    #[test]
    fn a_sync_that_cannot_be_built_fails_closed() {
        static SLOT: TranscriptSyncSlot = TranscriptSyncSlot::new(refused, record);
        static SEEN: Mutex<Vec<u32>> = Mutex::new(Vec::new());

        SLOT.downloaded(1);
        SLOT.start(|count| SEEN.lock().unwrap().push(count));
        SLOT.start(|_| SEEN.lock().unwrap().push(99));
        SLOT.downloaded(2);

        assert_eq!(SLOT.get().err(), Some(NOT_CONFIGURED));
        assert_eq!(SLOT.authorized_scope(), None);
        assert_eq!(SLOT.consent_generation(), 0);
        assert!(SLOT.recovery_consent().is_none());
        assert_eq!(
            SLOT.enqueue_deleted_ids(&["a".to_string()]),
            Err(NOT_CONFIGURED.to_string())
        );
        SLOT.notify_local_change();
        SLOT.notify_remote_change();
        SLOT.wake();

        assert_eq!(*SEEN.lock().unwrap(), vec![2]);
        assert_eq!(
            *EVENTS.lock().unwrap(),
            vec![
                (
                    "cloud_sync_config_invalid".to_string(),
                    "no helper".to_string()
                ),
                (
                    "cloud_sync_notifier_already_installed".to_string(),
                    "start called again; the first download notifier stays".to_string()
                ),
            ]
        );
    }
}
