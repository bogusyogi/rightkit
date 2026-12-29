//! The store operations `db_open` and `db_migrate` (`db_status` is served by `status`).
//!
//! The legacy store opened or upgraded a database through a chain of migrations. The native store
//! is created once in its final shape and rejects any other schema version, so `db_open` opens
//! the store (creating it when absent) and reports its identity, and `db_migrate` reports whether
//! the store is at the version this build writes: there is no upgrade step to run, a newer store
//! is refused, and a store of any other shape is left alone for `refresh` to set aside.

use crate::api::{BlueprintError, BlueprintRequest, RequestContext};
use crate::migrations::MigrationError;
use crate::model::Operation;
use crate::store::{self, StoreError};
use serde_json::{json, Value};
use std::path::Path;

fn open_error(error: StoreError) -> BlueprintError {
    match &error {
        StoreError::Migration(MigrationError::UnsupportedVersion(version)) => {
            let mut failure = BlueprintError::new(
                "blueprint_store_newer_schema",
                format!(
                    "the store is schema version {version}, newer than the {} this build supports; it is never rewritten",
                    store::LATEST_SCHEMA_VERSION
                ),
            );
            failure.details = Some(Box::new(json!({"schemaVersion": version,
                "supportedSchemaVersion": store::LATEST_SCHEMA_VERSION})));
            failure
        }
        _ => crate::engine_support::store_error(error),
    }
}

type StoredGeneration = (Option<String>, Option<Value>, (u64, u64));

fn identity(
    connection: &rightkit_db::rusqlite::Connection,
) -> Result<StoredGeneration, BlueprintError> {
    let envelope =
        store::read_generation_envelope(connection).map_err(crate::engine_support::store_error)?;
    let rows = store::stored_graph_rows(connection).map_err(crate::engine_support::store_error)?;
    let generation_id = envelope
        .as_ref()
        .and_then(|value| value.generation_id().map(str::to_owned));
    let observation = envelope.and_then(|value| value.source_observation);
    Ok((generation_id, observation, rows))
}

fn db_open(
    request: &BlueprintRequest,
    root: &Path,
    db_path: &Path,
) -> Result<Value, BlueprintError> {
    let existed = db_path.exists();
    if let Some(parent) = db_path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| {
            BlueprintError::new("blueprint_store_unavailable", error.to_string())
        })?;
    }
    let connection = store::open_store(Some(db_path)).map_err(open_error)?;
    let version = store::current_schema_version(&connection).map_err(open_error)?;
    let (generation_id, observation, (nodes, edges)) = identity(&connection)?;
    Ok(json!({
        "schemaVersion": 1,
        "operation": request.method.as_str(),
        "state": if existed { "opened" } else { "created" },
        "created": !existed,
        "repoRoot": root.to_string_lossy(),
        "storePath": db_path.to_string_lossy(),
        "storeSchemaVersion": version,
        "latestSchemaVersion": store::LATEST_SCHEMA_VERSION,
        "generationId": generation_id,
        "hasGeneration": generation_id.is_some(),
        "sourceObservation": observation,
        "counts": {"nodes": nodes, "edges": edges},
    }))
}

fn db_migrate(
    request: &BlueprintRequest,
    root: &Path,
    db_path: &Path,
) -> Result<Value, BlueprintError> {
    if !db_path.exists() {
        return Err(BlueprintError::new(
            "blueprint_store_missing",
            "graph store is missing",
        ));
    }
    let connection =
        store::open_store_read_only(db_path).map_err(crate::engine_support::store_error)?;
    let latest = store::LATEST_SCHEMA_VERSION;
    let base = json!({
        "schemaVersion": 1,
        "operation": request.method.as_str(),
        "repoRoot": root.to_string_lossy(),
        "storePath": db_path.to_string_lossy(),
        "latestSchemaVersion": latest,
        "migrated": false,
        "steps": [],
    });
    let version = match store::current_schema_version(&connection) {
        Ok(version) => version,
        Err(StoreError::Migration(MigrationError::UnsupportedVersion(found))) => {
            return Err(open_error(StoreError::Migration(
                MigrationError::UnsupportedVersion(found),
            )));
        }
        Err(error) => {
            let mut answer = base;
            answer["state"] = json!("incompatible");
            answer["storeSchemaVersion"] = Value::Null;
            answer["detail"] = json!(error.to_string());
            answer["remediation"] = json!(
                "the store is not a native Blueprint store; run refresh, which sets it aside and rebuilds"
            );
            return Ok(answer);
        }
    };
    let mut answer = base;
    answer["storeSchemaVersion"] = json!(version);
    if version == latest {
        answer["state"] = json!("current");
        answer["detail"] = json!(
            "the store is at the schema version this build writes; the schema has no upgrade steps"
        );
    } else {
        answer["state"] = json!("incompatible");
        answer["remediation"] = json!(
            "the store is not at the schema version this build writes; run refresh, which sets it aside and rebuilds"
        );
    }
    Ok(answer)
}

/// Dispatch of the store operations.
pub fn execute(
    request: &BlueprintRequest,
    context: &RequestContext,
    root: &Path,
    db_path: &Path,
) -> Result<Value, BlueprintError> {
    context.check()?;
    match request.method {
        Operation::DbOpen => db_open(request, root, db_path),
        Operation::DbMigrate => db_migrate(request, root, db_path),
        other => Err(BlueprintError::new(
            "unsupported_operation",
            format!("{} is not a store operation", other.as_str()),
        )),
    }
}
