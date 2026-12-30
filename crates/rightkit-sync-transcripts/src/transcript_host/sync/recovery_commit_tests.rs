use super::super::traits::HistorySession;
use super::*;
use crate::recovery_marker::{RecoveryConsent, ReplayReceipt};

static NEXT: AtomicU64 = AtomicU64::new(0);

struct Host(PathBuf);

impl TranscriptHost for Host {
    fn data_file(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }

    fn open_history(&self) -> Result<Box<dyn HistorySession>, String> {
        Err("history is outside this consent-only test".to_string())
    }

    fn history_changed(&self) {}
    fn busy_reason(&self) -> Option<&'static str> {
        None
    }
    fn recovery_pending(&self, _scope: &str) -> bool {
        false
    }
    fn recovery_complete(&self, _scope: &str, _generation: u64) -> Result<(), String> {
        Ok(())
    }
    fn now_ms(&self) -> u64 {
        0
    }
    fn downloaded(&self, _count: u32) {}
}

struct Files {
    root: PathBuf,
    consent: ConsentStore,
    scheduler: Scheduler,
}

impl Files {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "rightkit-recovery-consent-{}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&root).unwrap();
        let consent = ConsentStore {
            host: Arc::new(Host(root.clone())),
            file: "consent.json".to_string(),
            fence_file: "fence.json".to_string(),
            revocation_incomplete: AtomicBool::new(false),
            stop_unverified: AtomicBool::new(false),
            disable_requests: AtomicU64::new(0),
            stop_gate: Mutex::new(()),
            seen_epoch: AtomicU64::new(0),
            outbox_file: root.join("outbox.json"),
            outbox_lock: Arc::new(Mutex::new(())),
            account_changed_message: "account changed".to_string(),
            lock: Mutex::new(()),
        };
        {
            let _guard = consent.transition_guard().unwrap();
            let state = TranscriptSyncState {
                sync_enabled: true,
                epoch: 41,
                scope: ConsentScopeBinding {
                    authorized_scope: Some("owner".to_string()),
                    ..Default::default()
                },
                ..Default::default()
            };
            consent.write_locked(&state).unwrap();
            consent.write_fence(FenceState::Enabled, 41).unwrap();
        }
        Self {
            root,
            consent,
            scheduler: Scheduler::new(SchedulerPolicy::new(5, 5, 1), |_| {}),
        }
    }

    fn request_stop(&self) {
        let _gate = self.consent.stop_gate.lock().unwrap();
        self.consent.disable_requests.fetch_add(1, Ordering::AcqRel);
        self.consent
            .revocation_incomplete
            .store(true, Ordering::Release);
        self.scheduler.disable();
    }

    fn durable_revoke(&self) {
        let _guard = self.consent.transition_guard().unwrap();
        let mut state = self.consent.read_checked().unwrap();
        state.sync_enabled = false;
        self.consent
            .commit_transition(&mut state, true, true, 0)
            .unwrap();
    }
}

impl Drop for Files {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn proof() -> (ReplayReceipt, RecoveryConsent) {
    (
        ReplayReceipt {
            scope: "owner".to_string(),
            consent_generation: 0,
            cursor_committed: true,
        },
        RecoveryConsent {
            scope: "owner".to_string(),
            epoch: 41,
        },
    )
}

#[test]
fn revocation_before_admission_never_runs_marker_commit() {
    let files = Files::new();
    let (receipt, consent) = proof();
    files.request_stop();
    let mut called = false;
    let admitted = files
        .consent
        .commit_recovery_if_authorized(&files.scheduler, &receipt, &consent, &mut || {
            called = true;
            Ok(())
        })
        .unwrap();
    assert!(!admitted);
    assert!(!called);
    files.durable_revoke();
    assert!(!files.consent.read_checked().unwrap().sync_enabled);
}

#[test]
fn shutdown_before_admission_refuses_even_with_trusted_durable_consent() {
    let files = Files::new();
    let (receipt, consent) = proof();
    {
        let _gate = files.consent.stop_gate.lock().unwrap();
        files.scheduler.stop();
    }
    assert!(files.consent.recovery_state().unwrap().is_some());
    let mut called = false;
    let admitted = files
        .consent
        .commit_recovery_if_authorized(&files.scheduler, &receipt, &consent, &mut || {
            called = true;
            Ok(())
        })
        .unwrap();
    assert!(!admitted);
    assert!(!called);
}

#[test]
fn admitted_marker_commit_precedes_durable_revoke_without_blocking_stop_gate() {
    let files = Files::new();
    let (receipt, consent) = proof();
    let (entered_tx, entered_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    std::thread::scope(|threads| {
        let files = &files;
        let committing = threads.spawn(move || {
            files
                .consent
                .commit_recovery_if_authorized(&files.scheduler, &receipt, &consent, &mut || {
                    entered_tx.send(()).unwrap();
                    release_rx.recv_timeout(Duration::from_secs(5)).unwrap();
                    assert!(matches!(
                        files.consent.load_fence().unwrap(),
                        FenceRead::Valid(FenceState::Enabled, 41)
                    ));
                    replace_file_atomically(&files.root.join("marker.json"), b"retained")
                        .map_err(|error| error.to_string())
                })
                .unwrap()
        });
        entered_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(files.consent.stop_gate.try_lock().is_ok());
        files.request_stop();
        assert_ne!(files.scheduler.consent_generation(), 0);
        assert!(matches!(
            files.consent.lock.try_lock(),
            Err(TryLockError::WouldBlock)
        ));
        release_tx.send(()).unwrap();
        assert!(committing.join().unwrap());
    });
    assert_eq!(
        std::fs::read(files.root.join("marker.json")).unwrap(),
        b"retained"
    );
    files.durable_revoke();
    assert!(matches!(
        files.consent.load_fence().unwrap(),
        FenceRead::Valid(FenceState::Revoked, 42)
    ));
}
