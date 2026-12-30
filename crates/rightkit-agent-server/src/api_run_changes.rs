//! I1 — Run-scoped workspace change authoritativeness.
//!
//! The desktop "review" surface (Agent 3 / C1 / I1) needs one durable
//! object that captures every mutation a run produces, classifies each
//! entry, persists the inventory across restart, and lets the UI drive
//! stage / unstage / revert / comment / structured-revision actions.
//! Tool-call text alone ("```diff\\n...```") is never trusted — those
//! payloads can be doctored, dropped, or repeated. Mutations land here
//! through a per-tool `record_*` path that observes the actual filesystem
//! and git state at call boundaries.
//!
//! This module is a standalone authoring seam:
//!
//! - `run_changes_routes()` exposes the typed daemon routes.
//! - `run_changes_openapi_*` helpers register component schemas the
//!   integration lead wires into `api_contract/document.rs`.
//! - `RunChangeStore` is the persistence surface; the integration lead
//!   attaches it to `DaemonState` (this file does not touch `api.rs`).
//!
//! Design rules (locked 2026-07-20):
//!
//! - Every entry is keyed by a stable **mutation id** minted by the
//!   author (tool layer) so two captures of the same logical edit yield
//!   the same row. The store upserts on the mutation id.
//! - Git workspaces carry the canonical inventory. The store records a
//!   bounded Git state (HEAD + index fingerprint) and reconciles after
//!   each mutation. A non-Git workspace uses a deterministic bounded
//!   hash model keyed on `(path, mtime, size)`.
//! - Classifications are explicit enums; secret/large/binary/conflict
//!   rows stay in the inventory so the UI can render the right
//!   affordances without diffing the body.
//! - Restart survives: state lives in `<state root>/run_changes/<id>.bin`
//!   and is loaded lazily by `RunChangeStore::open`.
//! - Stale anchors track the `(mutation id, line)` reference; when the
//!   captured snapshot changes beyond a tolerance the anchor flips to
//!   `Stale` and the UI is told to surface it.
//! - The inventory is the source of truth for the "Review" / "Undo"
//!   actions — Undo replays the captured inverse op against the live
//!   workspace and rejects if the fingerprint no longer matches.

use axum::{
    extract::{Query, State},
    http::StatusCode,
    response::IntoResponse,
    routing::{get, post},
    Json, Router,
};
use rightkit_agent_engine_protocol::now_iso;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock, RwLock, RwLockWriteGuard};

use crate::api::DaemonState;

#[path = "api_run_changes/max_entries_per_run.rs"]
mod max_entries_per_run;
pub use max_entries_per_run::*;
#[path = "run_change_records.rs"]
mod run_change_records;
pub(crate) use run_change_records::Records;

#[path = "api_run_changes/observed_diff.rs"]
mod observed_diff;
pub(crate) use observed_diff::*;
