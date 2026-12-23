// `host.rs` — `RuntimeHost` is the registry + lifecycle owner for every
// `RuntimeService`. The host exists to back `runtime_health` and hold the
// registered live service instances.
//
// Execution is split: registered services report their own health, while
// top-level subsystem health can still be read from shell-owned state.

use std::sync::Arc;

use crate::runtime::health::{
    DbHealth, OauthHealth, OutboxHealth, RuntimeHealthSnapshot, ServiceHealth, SubsystemStatus,
    SyncHealth, WebviewHealth,
};
use crate::runtime::service::RuntimeService;

/// Runtime service names surfaced by `runtime_health`. Renaming any `name()`
/// is a breaking change for the frontend.
pub const SERVICE_NAMES: &[&str] = &["sync", "outbox", "app_lock"];

/// Owns the registry of `RuntimeService` impls used by `runtime_health`.
pub struct RuntimeHost {
    /// Registration-ordered list. Indexed by `SERVICE_NAMES` for diagnostics;
    /// iterated when building the `services` field of the health snapshot.
    services: Vec<Arc<dyn RuntimeService>>,
}

impl Default for RuntimeHost {
    fn default() -> Self {
        Self::new()
    }
}

impl RuntimeHost {
    /// Build a host with no registered services. Live services are added via
    /// `register_service` during setup.
    pub fn new() -> Self {
        Self { services: vec![] }
    }

    /// Register a service. Service names must be unique — duplicates are
    /// rejected.
    pub fn register_service(&mut self, svc: Arc<dyn RuntimeService>) -> Result<(), String> {
        let name = svc.name();
        if self.services.iter().any(|s| s.name() == name) {
            return Err(format!("service {name:?} is already registered"));
        }
        if !SERVICE_NAMES.contains(&name) {
            return Err(format!(
                "service {name:?} is not in SERVICE_NAMES; add it there first"
            ));
        }
        self.services.push(svc);
        Ok(())
    }

    /// Assemble a `RuntimeHealthSnapshot`. The host does not own a database
    /// or renderer; those reads come from the current runtime state and thin
    /// shell-side helpers.
    pub fn health_snapshot(
        &self,
        db: DbHealth,
        sync: SyncHealth,
        outbox: OutboxHealth,
        webview: WebviewHealth,
        oauth: OauthHealth,
    ) -> RuntimeHealthSnapshot {
        let services: Vec<ServiceHealth> = SERVICE_NAMES
            .iter()
            .map(|name| {
                // Look up a registered service by name; if not registered,
                // return an `Unwired` stub with the name populated.
                self.services
                    .iter()
                    .find(|s| s.name() == *name)
                    .map(|s| s.health_snapshot())
                    .unwrap_or_else(|| ServiceHealth::stub(name))
            })
            .collect();

        RuntimeHealthSnapshot {
            captured_at_ms: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis() as i64)
                .unwrap_or(0),
            db,
            sync,
            outbox,
            webview,
            oauth,
            services,
            timings: Default::default(),
        }
    }
}

impl RuntimeHost {
    /// Build an unavailable `DbHealth` payload for tests and locked startup.
    pub fn db_health_unwired(db_path: String) -> DbHealth {
        DbHealth {
            status: SubsystemStatus::Unwired,
            reason: Some(
                "Runtime repo layer not yet cut over; reading from crate::AppState in the command path."
                    .into(),
            ),
            db_path,
            reader_available: false,
            last_checkpoint_ms: None,
        }
    }

    pub fn sync_health_unwired() -> SyncHealth {
        SyncHealth {
            status: SubsystemStatus::Unwired,
            reason: Some(
                "Sync polling is owned by SyncService, but runtime_health still falls back to shell mirrors when the DB is closed."
                    .into(),
            ),
            cadence_mode: "unwired",
            current_lease_owner: None,
            lease_age_ms: None,
            last_account_error: None,
        }
    }

    pub fn oauth_health_unwired() -> OauthHealth {
        OauthHealth {
            status: SubsystemStatus::Unwired,
            reason: Some(
                "OAuthLoopbackService not cut over; oauth::run_flow still owns the PKCE flow."
                    .into(),
            ),
            flow_active: false,
            started_at_ms: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Named(&'static str);

    impl RuntimeService for Named {
        fn name(&self) -> &'static str {
            self.0
        }
        fn health_snapshot(&self) -> ServiceHealth {
            ServiceHealth::stub(self.0)
        }
    }

    #[test]
    fn register_service_rejects_duplicate_and_unknown_names() {
        let mut host = RuntimeHost::new();
        host.register_service(Arc::new(Named("sync"))).unwrap();
        assert!(host.register_service(Arc::new(Named("sync"))).is_err());
        assert!(host.register_service(Arc::new(Named("made_up"))).is_err());
    }

    #[test]
    fn health_snapshot_lists_every_service_slot_as_unwired() {
        let snap = RuntimeHost::new().health_snapshot(
            RuntimeHost::db_health_unwired("n/a".into()),
            RuntimeHost::sync_health_unwired(),
            OutboxHealth {
                status: SubsystemStatus::Idle,
                reason: None,
                pending: 0,
                queued: 0,
                retryable_failed: 0,
                stuck: 0,
            },
            WebviewHealth {
                status: SubsystemStatus::Idle,
                reason: None,
                hidden: false,
                suspended: false,
                hide_show_cycles: 0,
            },
            RuntimeHost::oauth_health_unwired(),
        );
        let names: Vec<&str> = snap.services.iter().map(|s| s.name).collect();
        assert_eq!(names, ["sync", "outbox", "app_lock"]);
        assert!(snap.services.iter().all(|s| s.phase == "unwired"));
    }
}
