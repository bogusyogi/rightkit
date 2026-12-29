// Daemon endpoint manifest, assembled structurally from per-domain group slices.
//
// The old design hard-coded a single `DAEMON_API_ENDPOINT_COUNT` (242) and a
// per-group `copy_endpoint_group(..., offset: usize)`. A drift between the
// constant and any group's literal count left a tail of EMPTY_API_ENDPOINT
// entries in the public `GET /api/contract` array and the OpenAPI document —
// a silent contract regression that the runner would happily ship.
//
// This module derives the count and offsets from the group slices at compile
// time. Adding or removing an endpoint in any group file resizes the manifest
// automatically; there is no separate integer to keep in sync.
//
// Uniqueness across the concatenated manifest is enforced at runtime by a
// focused test (see `engine/src/api_contract/tests/part_03.rs`)
// because const-fn `&str` equality is not stable on every supported toolchain
// version we ship to. The const-eval path here proves the manifest is well
// sized; the test proves it is well named.

use super::*;

#[path = "endpoints/group_01.rs"]
pub(super) mod group_01;
#[path = "endpoints/group_02.rs"]
pub(super) mod group_02;
#[path = "endpoints/group_03.rs"]
pub(super) mod group_03;
#[path = "endpoints/group_04.rs"]
pub(super) mod group_04;
#[path = "endpoints/group_05.rs"]
pub(super) mod group_05;
#[path = "endpoints/group_06.rs"]
pub(super) mod group_06;
#[path = "endpoints/group_07.rs"]
pub(super) mod group_07;
#[path = "endpoints/group_08.rs"]
pub(super) mod group_08;
#[path = "endpoints/group_09.rs"]
pub(super) mod group_09;
#[path = "endpoints/group_10.rs"]
pub(super) mod group_10;
#[path = "endpoints/group_11_run_changes.rs"]
pub(super) mod group_11;
#[path = "endpoints/group_12_desktop.rs"]
pub(super) mod group_12;
#[path = "endpoints/group_13_drivers.rs"]
pub(super) mod group_13;
#[path = "endpoints/group_14_inference.rs"]
pub(super) mod group_14;
#[path = "endpoints/group_15_cloud.rs"]
pub(super) mod group_15;
#[path = "endpoints/group_16_optional.rs"]
pub(super) mod group_16;
#[path = "endpoints/group_17_served.rs"]
pub(super) mod group_17;

pub(super) const EMPTY_API_ENDPOINT: ApiEndpoint = ApiEndpoint {
    method: "",
    path: "",
    summary: "",
};

/// Compile-time sum of the per-group sizes. Replacing a hand-counted constant
/// with this means an endpoint added to (or removed from) any group file
/// automatically resizes the manifest — there is no separate integer to keep
/// in sync. The sum is a `const` expression, not a `pub` constant, so callers
/// always go through the typed slice below.
pub(super) const DAEMON_API_ENDPOINT_COUNT: usize = const {
    group_01::ENDPOINT_GROUP_01.len()
        + group_02::ENDPOINT_GROUP_02.len()
        + group_03::ENDPOINT_GROUP_03.len()
        + group_04::ENDPOINT_GROUP_04.len()
        + group_05::ENDPOINT_GROUP_05.len()
        + group_06::ENDPOINT_GROUP_06.len()
        + group_07::ENDPOINT_GROUP_07.len()
        + group_08::ENDPOINT_GROUP_08.len()
        + group_09::ENDPOINT_GROUP_09.len()
        + group_10::ENDPOINT_GROUP_10.len()
        + group_11::ENDPOINT_GROUP_11_RUN_CHANGES.len()
        + group_12::ENDPOINT_GROUP_12_DESKTOP.len()
        + group_12::ENDPOINT_GROUP_12_DESKTOP_TAIL.len()
        + group_13::ENDPOINT_GROUP_13_DRIVERS.len()
        + group_14::ENDPOINT_GROUP_14_INFERENCE.len()
        + group_17::ENDPOINT_GROUP_17_SERVED.len()
};

/// Endpoints concatenated in group order. Group order is observable from the
/// public contract (the `endpoints` array in `GET /api/contract`); reordering
/// groups is a contract change and must be intentional.
pub(super) static DAEMON_API_ENDPOINT_ARRAY: [ApiEndpoint; DAEMON_API_ENDPOINT_COUNT] =
    build_daemon_api_endpoints();

pub(crate) const DAEMON_API_ENDPOINTS: &[ApiEndpoint] = &DAEMON_API_ENDPOINT_ARRAY;

/// Put `group` into `list` right before the endpoint `anchor` (method, path), or at the end when
/// the anchor is not there.
pub(super) fn insert_endpoints_before(
    list: &mut Vec<ApiEndpoint>,
    anchor: (&str, &str),
    group: &[ApiEndpoint],
) {
    let at = list
        .iter()
        .position(|endpoint| endpoint.method == anchor.0 && endpoint.path == anchor.1)
        .unwrap_or(list.len());
    list.splice(at..at, group.iter().copied());
}

/// The manifest this host serves: [`DAEMON_API_ENDPOINTS`] plus the endpoints of every optional
/// route set the host turned on (guest links, browser consent, cloud workspaces), so the contract
/// documents exactly the routes `api_router::build_router` mounts. Built once, after the host set
/// its options.
pub(crate) fn daemon_api_endpoints() -> &'static [ApiEndpoint] {
    static ACTIVE: std::sync::OnceLock<Vec<ApiEndpoint>> = std::sync::OnceLock::new();
    ACTIVE.get_or_init(|| {
        let mut list = DAEMON_API_ENDPOINTS.to_vec();
        if crate::host_options::guest_shares() {
            insert_endpoints_before(
                &mut list,
                ("GET", "/sessions/{id}/rewind/points"),
                &group_16::ENDPOINT_GROUP_16_GUEST_SHARES,
            );
        }
        if crate::host_options::browser_consent_routes() {
            insert_endpoints_before(
                &mut list,
                ("GET", "/delivery/status"),
                &group_16::ENDPOINT_GROUP_16_BROWSER_CONSENT,
            );
        }
        if crate::host_options::cloud_workspaces() {
            list.extend_from_slice(&group_15::ENDPOINT_GROUP_15_CLOUD);
        }
        list.retain(|endpoint| !removed_by_options(endpoint));
        list
    })
}

/// Whether `api_router::build_router` mounts the workflow router: the gate is on and its state
/// was built.
pub(crate) fn mounts_workflows(state: &DaemonState) -> bool {
    state.workflows_feature.is_enabled() && state.workflow_api_state.is_some()
}

/// [`daemon_api_endpoints`], without the workflow router's routes on a daemon that did not mount
/// it (rightkit#2385).
pub(super) fn mounted_api_endpoints(workflows: bool) -> &'static [ApiEndpoint] {
    static WITHOUT_WORKFLOWS: std::sync::OnceLock<Vec<ApiEndpoint>> = std::sync::OnceLock::new();
    if workflows {
        return daemon_api_endpoints();
    }
    WITHOUT_WORKFLOWS.get_or_init(|| {
        let mut list = daemon_api_endpoints().to_vec();
        list.retain(|endpoint| !workflow_router_path(endpoint.path));
        list
    })
}

/// Whether a host option removes this endpoint from the contract: the routes of a feature that
/// a host can turn off. The list is `data/option-gated-routes.json`, the file that also names the
/// routes [`crate::api_router::build_router`] mounts under each option (see
/// `option_gated_routes.rs`), so the two cannot drift.
pub(super) fn removed_by_options(endpoint: &ApiEndpoint) -> bool {
    crate::option_gated_routes::removed_by_options(endpoint.method, endpoint.path)
}

/// Whether only the workflow router (`api_workflows::build_router`) serves `path`.
pub(super) fn workflow_router_path(path: &str) -> bool {
    path.starts_with("/workflow")
        || path == "/runs"
        || path.starts_with("/runs/")
        || matches!(
            path,
            "/occurrences/{id}"
                | "/approvals/{id}"
                | "/effects/{id}"
                | "/attempts/{id}"
                | "/openapi.json"
        )
}
/// Every endpoint any group declares, the optional groups included, whatever the host's options
/// are. For the test that keeps `data/option-gated-routes.json` in step with these tables.
#[cfg(test)]
pub(crate) fn declared_endpoints() -> Vec<ApiEndpoint> {
    let mut list = DAEMON_API_ENDPOINTS.to_vec();
    list.extend_from_slice(&group_15::ENDPOINT_GROUP_15_CLOUD);
    list.extend_from_slice(&group_16::ENDPOINT_GROUP_16_GUEST_SHARES);
    list.extend_from_slice(&group_16::ENDPOINT_GROUP_16_BROWSER_CONSENT);
    list
}

pub(super) const fn copy_endpoint_group<const N: usize, const M: usize>(
    mut endpoints: [ApiEndpoint; N],
    group: [ApiEndpoint; M],
    offset: usize,
) -> [ApiEndpoint; N] {
    let mut index = 0;
    while index < M {
        endpoints[offset + index] = group[index];
        index += 1;
    }
    endpoints
}

pub(super) const fn build_daemon_api_endpoints() -> [ApiEndpoint; DAEMON_API_ENDPOINT_COUNT] {
    // Offsets are derived from the prefix sums of group sizes. The previous
    // hand-typed offsets (0, 28, 61, 89, 117, 148, 176, 204, 225, 233) drifted
    // when endpoints were added/removed; this sum chain makes every offset a
    // function of the slices above, so the only thing to maintain is the
    // per-group content.
    let endpoints = [EMPTY_API_ENDPOINT; DAEMON_API_ENDPOINT_COUNT];

    let off0 = 0;
    let off1 = off0 + group_01::ENDPOINT_GROUP_01.len();
    let off2 = off1 + group_02::ENDPOINT_GROUP_02.len();
    let off3 = off2 + group_03::ENDPOINT_GROUP_03.len();
    let off4 = off3 + group_04::ENDPOINT_GROUP_04.len();
    let off5 = off4 + group_05::ENDPOINT_GROUP_05.len();
    let off6 = off5 + group_06::ENDPOINT_GROUP_06.len();
    let off7 = off6 + group_07::ENDPOINT_GROUP_07.len();
    let off8 = off7 + group_08::ENDPOINT_GROUP_08.len();
    let off9 = off8 + group_09::ENDPOINT_GROUP_09.len();
    let off10 = off9 + group_10::ENDPOINT_GROUP_10.len();

    let endpoints = copy_endpoint_group(endpoints, group_01::ENDPOINT_GROUP_01, off0);
    let endpoints = copy_endpoint_group(endpoints, group_02::ENDPOINT_GROUP_02, off1);
    let endpoints = copy_endpoint_group(endpoints, group_03::ENDPOINT_GROUP_03, off2);
    let endpoints = copy_endpoint_group(endpoints, group_04::ENDPOINT_GROUP_04, off3);
    let endpoints = copy_endpoint_group(endpoints, group_05::ENDPOINT_GROUP_05, off4);
    let endpoints = copy_endpoint_group(endpoints, group_06::ENDPOINT_GROUP_06, off5);
    let endpoints = copy_endpoint_group(endpoints, group_07::ENDPOINT_GROUP_07, off6);
    let endpoints = copy_endpoint_group(endpoints, group_08::ENDPOINT_GROUP_08, off7);
    let endpoints = copy_endpoint_group(endpoints, group_09::ENDPOINT_GROUP_09, off8);
    let endpoints = copy_endpoint_group(endpoints, group_10::ENDPOINT_GROUP_10, off9);
    let off11 = off10 + group_11::ENDPOINT_GROUP_11_RUN_CHANGES.len();
    let off12 = off11 + group_12::ENDPOINT_GROUP_12_DESKTOP.len();
    let off13 = off12 + group_12::ENDPOINT_GROUP_12_DESKTOP_TAIL.len();
    let endpoints = copy_endpoint_group(endpoints, group_11::ENDPOINT_GROUP_11_RUN_CHANGES, off10);
    let endpoints = copy_endpoint_group(endpoints, group_12::ENDPOINT_GROUP_12_DESKTOP, off11);
    let endpoints = copy_endpoint_group(endpoints, group_12::ENDPOINT_GROUP_12_DESKTOP_TAIL, off12);
    let off14 = off13 + group_13::ENDPOINT_GROUP_13_DRIVERS.len();
    let endpoints = copy_endpoint_group(endpoints, group_13::ENDPOINT_GROUP_13_DRIVERS, off13);
    let off15 = off14 + group_14::ENDPOINT_GROUP_14_INFERENCE.len();
    let endpoints = copy_endpoint_group(endpoints, group_14::ENDPOINT_GROUP_14_INFERENCE, off14);
    copy_endpoint_group(endpoints, group_17::ENDPOINT_GROUP_17_SERVED, off15)
}

#[cfg(test)]
mod workflow_path_tests {
    #[test]
    fn a_retired_workflow_gate_drops_exactly_the_workflow_router_routes() {
        let dropped = super::DAEMON_API_ENDPOINTS
            .iter()
            .filter(|endpoint| super::workflow_router_path(endpoint.path))
            .count();
        assert_eq!(dropped, 46);
    }

    #[tokio::test]
    async fn a_daemon_with_the_workflow_gate_off_advertises_no_workflow_route() {
        use axum::{extract::State, response::Json};
        let state = crate::scratch_state::scratch_daemon();
        assert!(!super::mounts_workflows(&state));
        let Json(contract) = super::get_api_contract_handler(State(state.clone())).await;
        assert!(!contract
            .endpoints
            .iter()
            .any(|endpoint| super::workflow_router_path(endpoint.path)));
        let Json(document) = super::get_openapi_handler(State(state)).await;
        let paths = document["paths"].as_object().expect("paths");
        assert!(!paths.contains_key(&super::openapi_path("/workflows")));
        assert!(!paths.contains_key(&super::openapi_path("/runs")));
    }
}
