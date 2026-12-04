//! The closed stage-1 allowlist, enforced where the program's calls are admitted (SBX-2, CJ-17).
//!
//! A program's tool set is decided here by NAME against closed lists, and by nothing the caller
//! passed in: `PROGRAM_LOCAL_READ_TOOLS` for stage 1, plus `WORKSPACE_MUTATING_TOOLS` for stage 2.
//! It is never derived from a tool's `is_read_only()` (a network or interactive tool can be
//! read-only) and never from "everything except a denylist" (a tool added later would be
//! reachable). The caller-supplied spec list can only narrow the set, never widen it.
//!
//! Matching is exact on the string the dispatcher will receive. A name that is only an alias of an
//! allowed tool (different case, padded with spaces, a hyphen for an underscore) is refused: the
//! host dispatcher is never handed anything this module did not list.
//!
//! The same list guards every way a program can name a tool. The generated `tools` object holds
//! only these names, and `__cr_call` / `__cr_bridge` (which a program can also reach directly, by
//! alias or by building the name) arrive at the dispatch check in `run_js`, which tests the very
//! same `allowed` set. A nested `run_program`, `exec`, `pull_program_result` and every network,
//! browser or interactive tool are absent from both closed lists, so they are refused by
//! absence, not by a list of bad names.

use super::{ProgramProfile, ProgramToolSpec, PROGRAM_LOCAL_READ_TOOLS, WORKSPACE_MUTATING_TOOLS};

/// Whether `profile` admits the tool `name`, by exact match against the closed lists.
pub(super) fn admits(profile: ProgramProfile, name: &str) -> bool {
    PROGRAM_LOCAL_READ_TOOLS.contains(&name)
        || (profile == ProgramProfile::Workspace && WORKSPACE_MUTATING_TOOLS.contains(&name))
}

/// The tool names a program may call under `profile`: the names in `tools` that the closed lists
/// admit, each once, in the order given.
pub(super) fn admitted_names(profile: ProgramProfile, tools: &[ProgramToolSpec]) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for tool in tools {
        if admits(profile, &tool.name) && !names.contains(&tool.name) {
            names.push(tool.name.clone());
        }
    }
    names
}
