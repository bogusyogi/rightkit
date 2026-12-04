//! Connection access the gate runs on. The host implements it over its gated
//! reader/writer helpers, so a locked app yields the locked error; tests implement it over an
//! in-memory connection.

use rightkit_db::rusqlite::Connection;

/// The text a locked host must return as its error from [`ConnAccess::read`] and
/// [`ConnAccess::write`]; the gate maps exactly this text to the `app_locked` refusal.
pub const LOCKED_MESSAGE: &str = "The app is locked.";

/// How the gate reaches the host's database.
pub trait ConnAccess {
    /// True when the app lock forbids database access right now.
    fn is_locked(&self) -> bool;
    /// Run `f` on a read connection.
    fn read<T>(&self, f: impl FnOnce(&Connection) -> Result<T, String>) -> Result<T, String>;
    /// Run `f` on the writer connection.
    fn write<T>(&self, f: impl FnOnce(&Connection) -> Result<T, String>) -> Result<T, String>;
}

/// The reviewed tool table as the gate sees it. The one exposure table (`rightkit-agent-tools`'
/// `ExposureTable`) feeds the engine run, the CLI and this gateway; the host implements this
/// over it, so the gateway core takes no dependency on the tool crate.
pub trait ExposedTools {
    /// True when the tool exists and is offered on the gateway door.
    fn offered_to_gateway(&self, tool: &str) -> bool;
    /// True when the tool asks the person once before it acts.
    fn asks_once(&self, tool: &str) -> bool;
    /// True when the tool changes things (what a read-only door refuses).
    fn changes(&self, tool: &str) -> bool;
    /// True when the tool runs on another paired computer. Default: it does not.
    fn runs_elsewhere(&self, _tool: &str) -> bool {
        false
    }
}

/// What the table says about an admitted tool, for steps 6 and 7 of the gate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Admitted {
    pub asks_once: bool,
    pub changes: bool,
    /// The call runs on another paired computer, whose own gateway applies the same checks.
    pub runs_elsewhere: bool,
}

/// The tool-table form of gate steps 3 to 5, for a tool call: the tool must be in the table and
/// offered on this door ([`Denied::UnknownMethod`](crate::gate::Denied::UnknownMethod), so a held-back tool is not told apart from a
/// missing one), and must be on the agent's own tool list ([`Denied::ScopeNotAllowed`](crate::gate::Denied::ScopeNotAllowed)). The
/// level and door checks (`allow_level`, `allow_door`) still run after it, in the gate's order.
pub fn admit_tool<T: ExposedTools>(
    table: &T,
    agent_tools: &[String],
    tool: &str,
) -> Result<Admitted, crate::gate::Denied> {
    if !table.offered_to_gateway(tool) {
        return Err(crate::gate::Denied::UnknownMethod);
    }
    crate::gate::allow_scope(agent_tools, tool)?;
    Ok(Admitted {
        asks_once: table.asks_once(tool),
        changes: table.changes(tool),
        runs_elsewhere: table.runs_elsewhere(tool),
    })
}

/// [`admit_tool`] for a call made by a skill's step. The tool must pass the agent's own checks
/// first, then also be on the skill's pinned tool list: a skill narrows what its agent may do
/// and never adds to it, so a skill runs with no permission the agent was not separately given.
pub fn admit_skill_tool<T: ExposedTools>(
    table: &T,
    agent_tools: &[String],
    skill_tools: &[String],
    tool: &str,
) -> Result<Admitted, crate::gate::Denied> {
    let admitted = admit_tool(table, agent_tools, tool)?;
    crate::gate::allow_skill_tool(skill_tools, tool)?;
    Ok(admitted)
}
