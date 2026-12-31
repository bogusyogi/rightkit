//! Daemon wiring + per-router state for the workflow API surface
//! (WP-09 / ADR-0021).
//!
//! The router is built once per daemon process: the daemon constructs a
//! [`WorkflowApiState`], wraps it in `Arc`, and hands it to
//! [`build_router`]. From there the [`crate::api_workflows::routes`]
//! module owns the actual endpoint definitions; this module is just the
//! glue between the daemon and axum.
//!
//! The struct is intentionally cheap to clone-free (every field is already
//! `Arc`-wrapped or `Copy`) so handlers can hold a single `State<Arc<Self>>`
//! without re-locking behind a mutex.

#![forbid(unsafe_code)]
#![allow(clippy::items_after_test_module)]

use crate::api::AutomationCtx;
pub use crate::workflow::state::{Ed25519PackageVerifier, WorkflowApiState};
use axum::Router;

/// Build the full v1 axum router for the workflow control plane.
///
/// The returned `Router` is typed with [`AutomationCtx`] (the daemon's shared
/// state). Handlers reach the workflow per-router state via
/// `state.workflow_api_state`, and the daemon's [`crate::api_router`]
/// mounts the router through the same `merge` seam as every other surface.
///
/// The router exposes:
///
/// * `GET    /workflows`
/// * `GET    /workflows/{id}`
/// * `GET    /runs`
/// * `GET    /runs/{id}`
/// * `POST   /runs/{id}/cancel`
/// * `GET    /openapi.json`
///
/// This is the single seam the daemon uses to mount the surface into the
/// main router; the handler bodies live in [`crate::api_workflows::routes`].
pub fn build_router() -> Router<AutomationCtx> {
    crate::api_workflows::routes::router()
}
