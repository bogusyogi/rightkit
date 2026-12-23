//! The model-store cleanup a dictation app starts once per launch, off the startup thread.

use rightkit_dictation_models::{ane_cache_prune, retired_model_cleanup};
use rightkit_dictation_telemetry::telemetry;

/// Prune orphaned ANE compile temps and reclaim retired models, each on its own named thread. A
/// session opened by the owner (QA) starts neither. `app_version` and `log_prefix` are the host's.
pub fn start_background_maintenance(
    owner_session: bool,
    app_version: &'static str,
    log_prefix: &'static str,
) {
    if skipped(owner_session, telemetry::log_message) {
        return;
    }
    spawn_logged(
        "ane-cache-prune",
        "ane_cache_prune_spawn_failed",
        ane_cache_prune::prune_orphaned_ane_temps,
    );
    spawn_logged(
        "retired-model-reclaim",
        "retired_model_reclaim_spawn_failed",
        move || retired_model_cleanup::reclaim_after_upgrade(app_version, log_prefix),
    );
}

fn skipped(owner_session: bool, sink: fn(&str, &str)) -> bool {
    if owner_session {
        sink("background_maintenance_skipped", "owner_session");
    }
    owner_session
}

fn spawn_logged(name: &str, failed_event: &str, work: impl FnOnce() + Send + 'static) {
    if let Err(error) = std::thread::Builder::new()
        .name(name.to_string())
        .spawn(work)
    {
        telemetry::log_message(failed_event, &error.to_string());
    }
}

#[cfg(test)]
mod tests {
    use super::skipped;
    use std::sync::Mutex;

    static LOG: Mutex<Vec<String>> = Mutex::new(Vec::new());

    fn sink(event: &str, detail: &str) {
        LOG.lock().unwrap().push(format!("{event} {detail}"));
    }

    #[test]
    fn only_an_owner_session_skips_the_cleanup() {
        assert!(!skipped(false, sink));
        assert!(skipped(true, sink));
        assert_eq!(
            LOG.lock().unwrap().as_slice(),
            ["background_maintenance_skipped owner_session"]
        );
    }
}
