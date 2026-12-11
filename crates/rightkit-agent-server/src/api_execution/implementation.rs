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
