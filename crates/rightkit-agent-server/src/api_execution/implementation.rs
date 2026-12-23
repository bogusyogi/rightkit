include!("routes_and_types.rs");
include!("openapi.rs");
include!("backend_handlers.rs");
include!("process_handlers.rs");
include!("errors_and_resolution.rs");
include!("backend_settings.rs");
include!("workspace_store.rs");
include!("process_rows.rs");

#[cfg(test)]
#[path = "contract_tests.rs"]
mod contract_tests;
include!("tests_support.rs");
include!("tests_routes_schema.rs");
include!("tests_backend_overrides_a.rs");
include!("tests_backend_overrides_b.rs");
include!("tests_network_profiles.rs");
include!("tests_workspaces.rs");
include!("tests_process_lifecycle_a.rs");
include!("tests_process_lifecycle_b.rs");
include!("tests_process_logs_stdin.rs");
include!("tests_process_contract.rs");
