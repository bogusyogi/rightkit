//! The host as the engine that runs it calls it: a `device.*` call that arrives with no caller
//! label, as an app's command line makes it, and the link an owner run goes over.

use rightkit_engine_host::gate::{self, Gate};
use rightkit_engine_host::owner_run::OwnerRunLink;
use rightkit_job_queue::{JobError, JobResult};
use rightkit_mesh::devicelink::host_support::active_device_rows;
use serde_json::{Value, json};

use crate::run::{DeviceLinkHost, needs_owner_ui};

/// Whether `method` changes nothing, so a preview of it is the call itself.
fn reads_only(method: &str) -> bool {
    matches!(method, "device.identity" | "device.list")
}

/// Serves one `device.*` call from a caller that named no surface: the engine must own the
/// computer and run a device link, an owner-surface method is refused, and only a method that
/// reads may be previewed.
///
/// # Errors
///
/// `read_only`, `device_link_unavailable`, `owner_ui_required`, `dry_run_unsupported`, or the
/// host's own refusal.
pub fn call_unlabelled(
    gate: &Gate<'_>,
    host: Option<&DeviceLinkHost>,
    method: &str,
    params: &Value,
    dry_run: bool,
) -> JobResult<Value> {
    admit(gate, host, method, dry_run)?
        .call(method, params)
        .map_err(JobError::from)
}

/// The checks of [`call_unlabelled`], in order; the host when the call may go on to it.
fn admit<'h, H>(
    gate: &Gate<'_>,
    host: Option<&'h H>,
    method: &str,
    dry_run: bool,
) -> JobResult<&'h H> {
    gate.owned(method)?;
    let host = host.ok_or_else(gate::no_device_link)?;
    if needs_owner_ui(method) {
        return Err(gate.owner_ui_required(method));
    }
    if !reads_only(method) {
        gate::no_preview(method, dry_run)?;
    }
    Ok(host)
}

/// The paired computers of the owner's circle that are active, as `{devices}`. A read-only engine,
/// or one without a link, has none.
///
/// # Errors
///
/// The host's own refusal.
pub fn circle_devices(gate: &Gate<'_>, host: Option<&DeviceLinkHost>) -> JobResult<Value> {
    let Some(host) = host.filter(|_| !gate.read_only) else {
        return Ok(json!({ "devices": [] }));
    };
    let listed = host
        .call("device.list", &json!({}))
        .map_err(JobError::from)?;
    Ok(json!({ "devices": active_device_rows(&listed) }))
}

impl OwnerRunLink for DeviceLinkHost {
    fn remote(&self, params: &Value) -> JobResult<Value> {
        self.owner_run_remote(params).map_err(JobError::from)
    }

    fn here(&self) -> (String, bool) {
        self.owner_run_context()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_engine_without_a_link_has_no_circle_devices() {
        let gate = Gate {
            app: "Demo",
            owner_surfaces: "the panel",
            read_only: false,
        };
        let listed = circle_devices(&gate, None).map_err(|error| error.code);
        assert_eq!(listed, Ok(json!({ "devices": [] })));
    }

    fn code(read_only: bool, method: &str) -> String {
        let gate = Gate {
            app: "Demo",
            owner_surfaces: "the panel",
            read_only,
        };
        match call_unlabelled(&gate, None, method, &json!({}), true) {
            Ok(_) => String::new(),
            Err(error) => error.code,
        }
    }

    #[test]
    fn a_call_needs_the_owning_engine_and_then_a_link() {
        assert_eq!(code(true, "device.list"), "read_only");
        assert_eq!(code(false, "device.list"), "device_link_unavailable");
    }

    fn with_a_host(method: &str, dry_run: bool) -> Option<String> {
        let gate = Gate {
            app: "Demo",
            owner_surfaces: "the panel",
            read_only: false,
        };
        admit(&gate, Some(&()), method, dry_run)
            .err()
            .map(|error| error.code)
    }

    #[test]
    fn an_unlabelled_caller_approves_no_pairing() {
        for dry_run in [false, true] {
            assert_eq!(
                with_a_host("device.pair.approve", dry_run).as_deref(),
                Some("owner_ui_required")
            );
        }
    }

    #[test]
    fn a_revoke_has_no_preview() {
        assert_eq!(
            with_a_host("device.revoke", true).as_deref(),
            Some("dry_run_unsupported")
        );
        assert_eq!(with_a_host("device.revoke", false), None);
        assert_eq!(with_a_host("device.list", true), None);
    }

    #[test]
    fn only_identity_and_the_list_may_be_previewed() {
        assert!(reads_only("device.identity") && reads_only("device.list"));
        assert!(!reads_only("device.revoke"));
    }
}
