//! Store access shared by the engine and the layers under it.
use crate::api::BlueprintError;
use crate::graph;
use crate::store::{self, StoreError};
use serde_json::{json, Value};
use std::fs;
use std::path::Path;

#[derive(Debug, Clone, Copy)]
pub enum VerifiedConstructionReason {
    GraphMissing,
    UnrecoverableCorruption,
    /// The store was written by a newer schema than this build supports. It is
    /// set aside and rebuilt fresh (#482).
    NewerSchema,
    /// The persisted graph was built by an older graph schema or a different
    /// provider than this build supports. The graph is a rebuildable index, so
    /// it is set aside and rebuilt fresh (#482).
    IncompatibleGeneration,
}

impl VerifiedConstructionReason {
    pub fn code(self) -> &'static str {
        match self {
            Self::GraphMissing => "graph_missing",
            Self::UnrecoverableCorruption => "unrecoverable_corruption",
            Self::NewerSchema => "newer_schema",
            Self::IncompatibleGeneration => "incompatible_generation",
        }
    }
}

/// Owner-only construction authorization. Caller-provided reason/flags are
/// ignored; filesystem, SQLite & generation evidence decide eligibility.
pub fn verified_construction_reason(
    db_path: &Path,
) -> Result<Option<VerifiedConstructionReason>, BlueprintError> {
    if !db_path.is_file() {
        return Ok(Some(VerifiedConstructionReason::GraphMissing));
    }
    let mut older_schema = false;
    match store::open_store_read_only(db_path).and_then(|connection| {
        let version = store::current_schema_version(&connection)?;
        // A store written by an older schema is replaced, never upgraded in place (01.1).
        older_schema = version > 0 && version < crate::migrations::SCHEMA_VERSION;
        if version > crate::migrations::SCHEMA_VERSION {
            return Err(StoreError::Migration(
                crate::migrations::MigrationError::UnsupportedVersion(version as i64),
            ));
        }
        drop(connection);
        let connection = store::open_store_read_only(db_path)?;
        // Schema and provider identity live in the sealed envelope; reading the
        // whole graph here held a full second copy per root (#635).
        store::read_generation_envelope(&connection)
    }) {
        Ok(Some(_)) if older_schema => {
            stderr_line!(
                "blueprint store.older_schema: persisted store schema is older than supported {}; setting the store aside and rebuilding",
                crate::migrations::SCHEMA_VERSION
            );
            Ok(Some(VerifiedConstructionReason::IncompatibleGeneration))
        }
        Ok(Some(generation)) => {
            // Missing or unparseable schema/provider metadata is never defaulted
            // to the current values: it is incompatible and rebuilt (#482).
            let graph_schema = generation.schema_version;
            let provider_meta = generation.provider.as_ref().and_then(|value| {
                Some((value.get("id")?.as_str()?, value.get("version")?.as_str()?))
            });
            if let Some(persisted) = graph_schema.filter(|v| *v > graph::GRAPH_SCHEMA_VERSION) {
                stderr_line!(
                    "blueprint store.newer_schema: persisted graph schema {persisted} is newer than supported {}; setting the store aside and rebuilding",
                    graph::GRAPH_SCHEMA_VERSION
                );
                return Ok(Some(VerifiedConstructionReason::NewerSchema));
            }
            let compatible = matches!(
                (graph_schema, provider_meta),
                (Some(schema), Some((provider, provider_version)))
                    if schema == graph::GRAPH_SCHEMA_VERSION
                        && provider == "native-rust"
                        && provider_version == graph::PROVIDER_VERSION
            );
            if !compatible {
                stderr_line!(
                    "blueprint store.incompatible_generation: persisted graph schema/provider {graph_schema:?}/{provider_meta:?} is missing, unreadable or differs from supported {}/native-rust@{}; setting the store aside and rebuilding",
                    graph::GRAPH_SCHEMA_VERSION, graph::PROVIDER_VERSION
                );
                return Ok(Some(VerifiedConstructionReason::IncompatibleGeneration));
            }
            // A batched build's seed is not a generation: the build that sealed it is either still
            // running, and `build_and_publish` waits for its lease, or gone, and is built again.
            if is_build_seed(generation.source_observation.as_ref()) {
                return Ok(Some(VerifiedConstructionReason::GraphMissing));
            }
            Ok(None)
        }
        Ok(None) => Ok(Some(VerifiedConstructionReason::UnrecoverableCorruption)),
        Err(StoreError::Migration(crate::migrations::MigrationError::UnsupportedVersion(
            version,
        ))) if version > crate::migrations::SCHEMA_VERSION as i64 => {
            stderr_line!(
                "blueprint store.newer_schema: persisted schema version {version} is newer than supported {}; setting the store aside and rebuilding",
                crate::migrations::SCHEMA_VERSION
            );
            Ok(Some(VerifiedConstructionReason::NewerSchema))
        }
        Err(StoreError::Sqlite(error)) if error.to_string().contains("file is not a database") => {
            Ok(Some(VerifiedConstructionReason::UnrecoverableCorruption))
        }
        // A build killed between creating the file and committing its schema leaves this.
        Err(StoreError::Migration(crate::migrations::MigrationError::Sqlite(error)))
            if error.to_string().contains("no such table: meta") =>
        {
            Ok(Some(VerifiedConstructionReason::UnrecoverableCorruption))
        }
        Err(error) => Err(store_error(error)),
    }
}

pub const BATCHED_BUILD_SEED_DIGEST: &str = "batched-build-in-progress";

/// Whether a sealed source observation is the one a batched build seals on its empty seed, before
/// the single commit that publishes the build.
pub fn is_build_seed(observation: Option<&Value>) -> bool {
    observation
        .and_then(|observation| observation.get("statusDigest"))
        .and_then(Value::as_str)
        == Some(BATCHED_BUILD_SEED_DIGEST)
}

pub fn now_unix_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| u64::try_from(duration.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

pub fn open_store(path: &Path) -> Result<rightkit_db::rusqlite::Connection, BlueprintError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|error| {
            BlueprintError::new("blueprint_store_unavailable", error.to_string())
        })?;
    }
    store::open_store(Some(path)).map_err(store_error)
}

pub fn store_error(error: StoreError) -> BlueprintError {
    let code = match &error {
        StoreError::GenerationNotFound | StoreError::GenerationMismatch { .. } => {
            "blueprint_store_missing"
        }
        StoreError::GenerationTooLarge { .. } => "blueprint_generation_too_large",
        StoreError::Sqlite(inner) if sqlite_lock_contention(inner) => "blueprint_store_busy",
        StoreError::Sqlite(_)
        | StoreError::Migration(_)
        | StoreError::Json(_)
        | StoreError::InvalidGeneration(_)
        | StoreError::Path(_) => "blueprint_store_corrupt",
    };
    let mut failure = BlueprintError::new(code, error.to_string());
    if let StoreError::GenerationTooLarge { rows, limit } = &error {
        failure.details = Some(Box::new(json!({"rows": rows, "limitRows": limit})));
    }
    failure
}

/// A lock another connection holds: the store is intact and the request can be retried.
fn sqlite_lock_contention(error: &rightkit_db::rusqlite::Error) -> bool {
    matches!(
        error,
        rightkit_db::rusqlite::Error::SqliteFailure(failure, _)
            if matches!(
                failure.code,
                rightkit_db::rusqlite::ErrorCode::DatabaseBusy
                    | rightkit_db::rusqlite::ErrorCode::DatabaseLocked
            )
    )
}

#[cfg(test)]
mod store_error_tests {
    use super::*;

    #[test]
    fn a_locked_store_is_retryable_not_corrupt() {
        let busy = rightkit_db::rusqlite::ffi::Error {
            code: rightkit_db::rusqlite::ErrorCode::DatabaseBusy,
            extended_code: 5,
        };
        let error = store_error(StoreError::Sqlite(
            rightkit_db::rusqlite::Error::SqliteFailure(busy, None),
        ));
        assert_eq!(error.code, "blueprint_store_busy");
    }
}
