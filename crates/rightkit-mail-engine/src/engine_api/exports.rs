//! Group 11, agent files (engine-split Move 8): `agents.import_file` and `agents.clear_exports`.
//! They moved from `commands/agents.rs`, which read the shell's database and the shell's own
//! idea of the export folder; in process mode the first was a closed database and the second a
//! folder the core (which hosts the agent service and writes the exports) did not share by
//! construction. Both now run where the exports are written and read: the core, over the data
//! folder it owns (`EngineCtx::data_dir`, through `agent::export::root_in`).
//!
//! These are the user's own Settings actions. No agent request reaches them: the agent service
//! has its own allowlist without these names, the agent tree never names the engine facade, and
//! over the UI service every frame needs the session secret only the shell holds. No path crosses
//! the boundary in either direction: the bytes arrive base64 and are stored under a neutral name.
//! UI-free.

use std::collections::HashMap;

use serde::Deserialize;
use serde_json::Value;

use super::{finish, parse, EngineCtx, EngineError, Handler};
use crate::agent::export;
use crate::agent::import_file as imp;

pub(crate) const IMPORT_FILE: &str = "agents.import_file";
pub(crate) const CLEAR_EXPORTS: &str = "agents.clear_exports";

/// Register every method of this group. One line in `method_table` calls it.
pub(super) fn register(table: &mut HashMap<&'static str, Handler>) {
    let methods: [(&'static str, Handler); 2] = [
        (IMPORT_FILE, import_file as Handler),
        (CLEAR_EXPORTS, clear_exports as Handler),
    ];
    super::register_methods(table, methods);
}

#[derive(Deserialize)]
struct ImportParams {
    agent_id: String,
    name: String,
    data_b64: String,
}

/// Give an agent a file the user chose: the agent must be paired and able to draft, then the
/// bytes go through the same caps, `.blocked` types and Windows scan as an export.
fn import_file(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    let p: ImportParams = parse(IMPORT_FILE, params)?;
    finish(import(ctx, p))
}

fn import(ctx: &EngineCtx, p: ImportParams) -> Result<imp::Imported, String> {
    let ImportParams {
        agent_id,
        name,
        data_b64,
    } = p;
    let id = agent_id.clone();
    ctx.read("agent_import_file", move |conn| {
        imp::check_agent(conn, &id).map_err(|e| e.message().to_string())
    })?;
    let bytes = imp::decode(&data_b64).map_err(|e| e.message().to_string())?;
    drop(data_b64);
    imp::import(
        &export::root_in(ctx.data_dir()),
        &agent_id,
        &name,
        &bytes,
        &imp::defender_scan,
    )
    .map_err(|e| e.message().to_string())
}

/// Delete the files agents exported with `attachment`. Returns how many were removed.
fn clear_exports(ctx: &EngineCtx, _params: Value) -> Result<Value, EngineError> {
    finish(crate::agent::export::clear(&export::root_in(
        ctx.data_dir(),
    )))
}
