use super::native_types::{ModelToolInterface, ToolRegistry};
use crate::tool_trait::Tool;

// Deferred / lazy tool loading (par §#157).
//
// Claude Code's ToolSearchTool keeps the model-visible prelude small: a core
// set of always-on tools ships full schemas every turn, everything else is
// discoverable via `tool_search` and only bound into the request once the
// agent has scoped it by name. `tool_search.rs` already implements the
// discovery half; this module supplies the CORE allowlist and the registry
// state that turns deferral on/off, so `ToolRegistry` can tell a caller
// which tools belong in the always-on prelude and which are deferred by
// default when lazy mode is enabled.
//
// This is a token-tax reduction, not a capability change: a deferred tool
// remains fully registered and dispatchable by name (see
// `execute_single_tool_call` in the engine, which looks tools up by name
// regardless of prelude membership). Lazy mode only changes which schemas
// `tool_defs_for_messages` (below) serializes into the provider request by
// default.
//
// P0-C (docs/canon/daemon-master-canon-atoms.md, Lane 2) moved that serialization
// policy — monotonic promotion, canonical ordering, and the schema-byte
// ceiling — into this crate. It previously lived as private fns
// (`tool_defs_for_messages` / `scoped_deferred_tool_names`) in the binary
// crate (`engine/host-app/src/provider_client.rs`) while the core-tool
// allowlist above lived here — a split with no cross-cutting tests. This
// module is now the single owner of both halves.

/// Always-on core toolset: the minimal set an agent needs to read, edit,
/// run shell commands, search, and discover the rest. Mirrors Claude Code's
/// always-resident core (read/edit/shell/search/tool_search itself).
pub const CORE_TOOL_NAMES: &[&str] = &[
    "read_file",
    "write_file",
    "edit_file",
    "multi_edit",
    "apply_patch",
    "shell",
    "powershell",
    "search",
    "list_files",
    "tool_search",
    "todo_write",
    "ask_user",
    "exit_plan_mode",
];

/// True when `name` is in the always-on core set (ships its schema in the
/// prelude regardless of lazy mode).
pub fn is_core_tool(name: &str) -> bool {
    CORE_TOOL_NAMES.contains(&name)
}

pub const FIXED_V1_TOOL_NAMES: &[&str] = &[
    "read_file",
    "edit_file",
    "write_file",
    "shell",
    "search",
    "tool_search",
    "todo_write",
    "ask_user",
    "exec",
];

// ── Per-route default interface (host option, off until the host installs it) ──

static ROUTE_MODEL_INTERFACES: std::sync::OnceLock<
    std::collections::HashMap<String, ModelToolInterface>,
> = std::sync::OnceLock::new();

fn route_key(route: &str) -> String {
    route.trim().to_ascii_lowercase()
}

/// Install, once per process and before the first session is built, the tool interface a route
/// uses when its config names none. A route is a provider id (or any key the host passes to
/// [`route_model_interface`]), matched without regard to case or surrounding spaces. Returns
/// `false`, changing nothing, when a table was already installed. Until it is called every route
/// has no default and keeps the interface it was configured with, as before.
///
/// `ModelToolInterface::FixedV1` sends the same tool block on every request of a session (a
/// small fixed set plus `tool_search` and `exec`), so a provider that caches by tool-array
/// bytes keeps its cache across turns; `LegacyPromoted` adds a promoted tool to the block (and
/// ages the oldest out), which changes those bytes. Leave a route that already holds its block
/// still (Anthropic inline tool additions) out of the table.
pub fn set_route_model_interfaces(
    routes: impl IntoIterator<Item = (String, ModelToolInterface)>,
) -> bool {
    let table = routes
        .into_iter()
        .map(|(route, interface)| (route_key(&route), interface))
        .collect();
    ROUTE_MODEL_INTERFACES.set(table).is_ok()
}

/// The host's default interface for `route`, if it installed one.
pub fn route_model_interface(route: &str) -> Option<ModelToolInterface> {
    ROUTE_MODEL_INTERFACES
        .get()?
        .get(&route_key(route))
        .copied()
}

/// The interface a session on `route` uses: the one its config names, else the host's default
/// for the route, else `LegacyPromoted`.
pub fn effective_model_interface(
    route: &str,
    configured: Option<ModelToolInterface>,
) -> ModelToolInterface {
    configured
        .or_else(|| route_model_interface(route))
        .unwrap_or_default()
}

// ── P0-C 2a: monotonic promotion ────────────────────────────────────────────

/// Per-call cap on the number of deferred/promoted tool schemas serialized
/// into a single request's tool block. Kept unchanged from the pre-lane
/// value; distinct from [`MAX_ACCUMULATED_PROMOTED_TOOLS`], the session
/// ceiling.
pub const MAX_SCOPED_DEFERRED_TOOL_SCHEMAS: usize = 16;

/// Session-lifetime ceiling on the accumulated (monotonic, never-demoted)
/// promoted-tool set. A session may discover more tools via `tool_search`
/// than fit in one request's schema block; this bounds unbounded growth of
/// the tracked set itself. Seeded per P0-C DECISION-4 — tune later.
pub const MAX_ACCUMULATED_PROMOTED_TOOLS: usize = 48;

/// Hard ceiling on serialized tool-schema bytes for one request. Exceeding
/// it is a typed error ([`ToolSchemaBudgetExceeded`]), never a silent
/// overrun of the provider's context window by an unbounded schema block.
pub const MAX_TOOL_SCHEMA_BYTES: usize = 256 * 1024;

/// One promotion recorded at a turn boundary, with an attributable reason
/// for telemetry (P0-C 2d).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolPromotionEvent {
    pub tool_name: String,
    pub reason: &'static str,
}

/// Session-lifetime, monotonically-growing set of deferred tool names that
/// `tool_search` has scoped into visibility. Tools are never demoted: once
/// promoted, a tool stays a promotion candidate for the rest of the session.
/// Evaluate this only at turn boundaries — once per outbound provider
/// request, never mid-turn — via [`PromotedToolState::accumulate`].
#[derive(Debug, Default, Clone)]
pub struct PromotedToolState {
    promoted: std::collections::HashSet<String>,
    /// Names ordered by last-scoped position: the first element is the tool
    /// scoped longest ago, the last is the most recently (re-)scoped.
    /// `scoped_for_request` reads from the tail, so the per-call schema cap
    /// is a recency window — the tools the model most recently discovered
    /// ship, older promotions age out of the block but stay dispatchable by
    /// name and re-enter on re-scope. (CQ-11: the previous take-from-front
    /// priority permanently starved every promotion past the cap.)
    order: Vec<String>,
    /// Names in the order they were first promoted (never reordered). The request's tool block
    /// lists promoted deferred tools in this order after the base tools, so a new promotion is
    /// appended and every byte before it stays the same for prefix caches.
    promotion_order: Vec<String>,
}

impl PromotedToolState {
    pub fn new() -> Self {
        Self::default()
    }

    /// Evaluate one turn boundary: scan `messages` for `tool_search` results
    /// and fold any newly-discovered tool names into the accumulated set.
    /// Idempotent for an unchanged message list — calling it twice with the
    /// same `messages` yields the same state and no new promotion (a name the
    /// ceiling refused is reported again). Returns every promotion (or
    /// promotion-refused-by-ceiling) event recorded this turn.
    ///
    /// `scoped_deferred_tool_names` is deterministic (transcript order, then
    /// name order within one result), so `order` never depends on HashSet
    /// iteration. Re-scoping an already-promoted name refreshes its recency
    /// position without emitting a second promotion event or touching the
    /// ceiling.
    pub fn accumulate(
        &mut self,
        messages: &[rightkit_agent_engine_protocol::TranscriptMessage],
    ) -> Vec<ToolPromotionEvent> {
        let mut events = Vec::new();
        for name in scoped_deferred_tool_names(messages) {
            if self.promoted.contains(&name) {
                // Re-scope: refresh recency so a still-needed tool is not
                // aged out of the serialization window by unrelated later
                // promotions.
                if let Some(pos) = self.order.iter().position(|n| *n == name) {
                    let name = self.order.remove(pos);
                    self.order.push(name);
                }
                continue;
            }
            if self.promoted.len() >= MAX_ACCUMULATED_PROMOTED_TOOLS {
                events.push(ToolPromotionEvent {
                    tool_name: name,
                    reason: "accumulated-ceiling-reached",
                });
                continue;
            }
            self.promoted.insert(name.clone());
            self.order.push(name.clone());
            self.promotion_order.push(name.clone());
            events.push(ToolPromotionEvent {
                tool_name: name,
                reason: "tool_search-scoped",
            });
        }
        events
    }

    /// Where `name` stands in first-promotion order; `None` when it was never promoted.
    pub fn promotion_rank(&self, name: &str) -> Option<usize> {
        self.promotion_order
            .iter()
            .position(|promoted| promoted == name)
    }

    /// Every tool ever promoted this session (monotonic — never shrinks).
    pub fn promoted_names(&self) -> &std::collections::HashSet<String> {
        &self.promoted
    }

    pub fn promoted_count(&self) -> usize {
        self.promoted.len()
    }

    /// The subset of the accumulated set that fits the per-call serialization
    /// cap — the most recently scoped tools win slots, so a promotion beyond
    /// the cap still ships and re-scoping a starved-out tool restores it.
    pub fn scoped_for_request(&self) -> std::collections::HashSet<String> {
        self.recent_without(|_| false)
    }

    /// [`Self::scoped_for_request`], giving no slot to a name `ships_anyway` answers for.
    fn recent_without(
        &self,
        ships_anyway: impl Fn(&str) -> bool,
    ) -> std::collections::HashSet<String> {
        self.order
            .iter()
            .rev()
            .filter(|name| !ships_anyway(name))
            .take(MAX_SCOPED_DEFERRED_TOOL_SCHEMAS)
            .cloned()
            .collect()
    }
}

/// Names scoped by `tool_search` results in `messages`, ordered by
/// last-scoped position (earliest-scoped first). Deterministic: transcript
/// order for the results, sorted names within one result — never HashSet
/// iteration order.
fn scoped_deferred_tool_names(
    messages: &[rightkit_agent_engine_protocol::TranscriptMessage],
) -> Vec<String> {
    use rightkit_agent_engine_protocol::TranscriptMessage;

    let tool_search_call_ids = messages
        .iter()
        .filter_map(|message| match message {
            TranscriptMessage::Assistant { tool_calls, .. } => Some(tool_calls),
            _ => None,
        })
        .flat_map(|tool_calls| tool_calls.iter())
        .filter(|call| call.name == "tool_search")
        .map(|call| call.id.clone())
        .collect::<std::collections::HashSet<_>>();

    if tool_search_call_ids.is_empty() {
        return Vec::new();
    }

    // Union every tool_search result in this message list — not just the
    // most recent one — so a tool found in an earlier call is not dropped
    // once a later, unrelated tool_search result becomes the newest. This is
    // the direct fix for the pre-lane `.rev().find_map(...)` bug: a tool
    // found in call 1 used to disappear from the prelude after call 2.
    // A name moves to the end each time it is scoped, so position encodes
    // last-scoped recency.
    let mut names: Vec<String> = Vec::new();
    for message in messages {
        if let TranscriptMessage::Tool {
            tool_call_id,
            summary,
            is_error: false,
            ..
        } = message
        {
            if tool_search_call_ids.contains(tool_call_id) {
                if let Some(found) = tool_names_from_tool_search_result(summary) {
                    let mut found: Vec<String> = found.into_iter().collect();
                    found.sort();
                    for name in found {
                        if let Some(pos) = names.iter().position(|n| *n == name) {
                            names.remove(pos);
                        }
                        names.push(name);
                    }
                }
            }
        }
    }
    names
}

/// The names a queried `tool_search` found. The no-query name index (its entries carry a
/// `category`) asks for nothing, and a core tool already ships in every request.
fn tool_names_from_tool_search_result(summary: &str) -> Option<std::collections::HashSet<String>> {
    let values = serde_json::from_str::<serde_json::Value>(summary).ok()?;
    let names = values
        .as_array()?
        .iter()
        .filter(|item| item.get("category").is_none())
        .filter_map(|item| item.get("name").and_then(|name| name.as_str()))
        .filter(|name| !name.trim().is_empty() && !is_core_tool(name))
        .map(|name| name.to_string())
        .collect::<std::collections::HashSet<_>>();
    Some(names)
}

// ── P0-C 2b/2c: canonical ordering + schema-byte ceiling ────────────────────

/// Typed error for DoD (1): schema bytes exceeding the configured ceiling is
/// a typed error, never a silent overrun.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolSchemaBudgetExceeded {
    pub bytes: usize,
    pub ceiling: usize,
}

impl std::fmt::Display for ToolSchemaBudgetExceeded {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "tool schema block is {} bytes, exceeding the {}-byte ceiling",
            self.bytes, self.ceiling
        )
    }
}

impl std::error::Error for ToolSchemaBudgetExceeded {}

fn process_resource_available(tool: &dyn Tool) -> bool {
    let Some(kind) = tool.process_resource_kind() else {
        return true;
    };

    #[cfg(feature = "host")]
    let available = crate::process_resource_authority::process_resource_governor()
        .map(|governor| governor.capability_available(kind))
        .unwrap_or(true);

    #[cfg(not(feature = "host"))]
    let available = {
        let _ = kind;
        false
    };

    available
}

/// Build the provider-facing tool definition block for one request.
///
/// Canonical order (P0-C 2b): tools are sorted by name before
/// serialization, so a membership change appends rather than reshuffling
/// every downstream byte — a precondition for the cache-prefix linkage in
/// `tool_defs_for_messages_checked` / provider_client.rs (P0-C 2c).
///
/// `promoted` supplies the session's accumulated promotion state; deferred
/// tools not in `promoted.scoped_for_request()` are withheld, exactly as
/// before this lane. A deferred tool withheld here remains fully registered
/// and dispatchable by name — this only changes what ships in the request's
/// `tools` block.
pub fn tool_defs_for_messages(
    tools: &ToolRegistry,
    promoted: &PromotedToolState,
) -> Vec<serde_json::Value> {
    if tools.model_interface() == ModelToolInterface::FixedV1 {
        return fixed_v1_tool_defs(tools);
    }
    let scoped_deferred_tools = promoted.recent_without(|name| tools.is_eager_tool(name));
    // `Some(rank)` for a deferred tool shipped because `tool_search` promoted it, `None` for a
    // tool that ships on its own (prelude or eager).
    let promoted_rank = |tool: &dyn Tool| {
        let deferred = tool.defer_schema_by_default() || !tools.is_prelude_tool(tool.name());
        if deferred && !tools.is_eager_tool(tool.name()) {
            Some(promoted.promotion_rank(tool.name()).unwrap_or(usize::MAX))
        } else {
            None
        }
    };
    let mut selected: Vec<&Box<dyn Tool>> = tools
        .all()
        .iter()
        .filter(|tool| process_resource_available(tool.as_ref()))
        .filter(|tool| {
            promoted_rank(tool.as_ref()).is_none() || scoped_deferred_tools.contains(tool.name())
        })
        .collect();
    // The base tools sorted by name, then the promoted ones in the order they were first
    // promoted: a promotion appends to the block instead of landing mid-way through it, so the
    // bytes before it are unchanged and a prefix cache keeps them (`at(beta) < at(alpha)` after
    // beta, then alpha, were promoted).
    selected.sort_by(|a, b| {
        let key = |tool: &dyn Tool| match promoted_rank(tool) {
            None => (0usize, 0usize),
            Some(rank) => (1, rank),
        };
        key(a.as_ref())
            .cmp(&key(b.as_ref()))
            .then_with(|| a.name().cmp(b.name()))
    });
    selected
        .into_iter()
        .map(|tool| {
            serde_json::json!({
                "type": "function",
                "function": {
                    "name": tool.name(),
                    "description": tool.description(),
                    "parameters": tool_parameters(tool.input_schema()),
                }
            })
        })
        .collect()
}

/// Every deferred tool's definition, sorted by name, for providers that surface a deferred tool
/// inside the conversation (Anthropic inline tool additions) instead of editing the tools array.
/// Empty for the fixed interface, which has no deferred tools. The set is stable for the session
/// (it does not depend on what `tool_search` has scoped), so the tools block stays byte-identical.
pub fn deferred_tool_defs(tools: &ToolRegistry) -> Vec<serde_json::Value> {
    if tools.model_interface() == ModelToolInterface::FixedV1 {
        return Vec::new();
    }
    let mut deferred: Vec<&Box<dyn Tool>> = tools
        .all()
        .iter()
        .filter(|tool| process_resource_available(tool.as_ref()))
        .filter(|tool| tool.defer_schema_by_default() || !tools.is_prelude_tool(tool.name()))
        .filter(|tool| !tools.is_eager_tool(tool.name()))
        .collect();
    deferred.sort_by(|a, b| a.name().cmp(b.name()));
    deferred
        .into_iter()
        .map(|tool| {
            serde_json::json!({
                "type": "function",
                "function": {
                    "name": tool.name(),
                    "description": tool.description(),
                    "parameters": tool_parameters(tool.input_schema()),
                }
            })
        })
        .collect()
}

/// A tool's input schema as it goes into a provider request: with
/// `tool_options::set_tool_schema_strict_enums`, through [`enum_for_strict_validators`].
fn tool_parameters(schema: serde_json::Value) -> serde_json::Value {
    if crate::tool_options::tool_schema_strict_enums() {
        enum_for_strict_validators(schema)
    } else {
        schema
    }
}

pub fn fixed_v1_tool_defs(tools: &ToolRegistry) -> Vec<serde_json::Value> {
    FIXED_V1_TOOL_NAMES
        .iter()
        .filter_map(|name| tools.get(name))
        .map(|tool| {
            serde_json::json!({
                "type": "function",
                "function": {
                    "name": tool.name(),
                    "description": tool.description(),
                    "parameters": tool_parameters(tool.input_schema()),
                }
            })
        })
        .collect()
}

/// [`tool_defs_for_messages`], failing closed with a typed error when the
/// serialized block exceeds [`MAX_TOOL_SCHEMA_BYTES`].
pub fn tool_defs_for_messages_checked(
    tools: &ToolRegistry,
    promoted: &PromotedToolState,
) -> Result<Vec<serde_json::Value>, ToolSchemaBudgetExceeded> {
    let defs = tool_defs_for_messages(tools, promoted);
    let bytes = serde_json::to_vec(&defs)
        .map(|v| v.len())
        .unwrap_or(usize::MAX);
    if bytes > MAX_TOOL_SCHEMA_BYTES {
        return Err(ToolSchemaBudgetExceeded {
            bytes,
            ceiling: MAX_TOOL_SCHEMA_BYTES,
        });
    }
    Ok(defs)
}

/// Convenience, stateless wrapper: builds a fresh [`PromotedToolState`] from
/// the full `messages` history in one shot. Byte-identical to the pre-lane
/// helper's contract for a single message-history snapshot (every existing
/// caller that recomputes from full history each call keeps working), but
/// production call sites should thread a persistent `PromotedToolState`
/// through `accumulate` at each turn boundary instead, so promotion stays
/// monotonic across calls that each see only a growing message window.
pub fn tool_defs_for_full_history(
    tools: &ToolRegistry,
    messages: &[rightkit_agent_engine_protocol::TranscriptMessage],
) -> Vec<serde_json::Value> {
    let mut promoted = PromotedToolState::new();
    promoted.accumulate(messages);
    tool_defs_for_messages(tools, &promoted)
}

/// Strict validators reject `oneOf`/`anyOf` lists of string `const`s, so such a
/// list is sent as `{"type": "string", "enum": [...]}` (description kept).
/// Walks `properties` and `items`; every other shape is left as it is.
pub fn enum_for_strict_validators(mut schema: serde_json::Value) -> serde_json::Value {
    use serde_json::Value;
    let Some(object) = schema.as_object_mut() else {
        return schema;
    };
    for key in ["oneOf", "anyOf"] {
        let consts: Option<Vec<Value>> =
            object
                .get(key)
                .and_then(Value::as_array)
                .and_then(|variants| {
                    if variants.is_empty() {
                        return None;
                    }
                    variants
                        .iter()
                        .map(|variant| {
                            let variant = variant.as_object()?;
                            let value = variant.get("const").filter(|v| v.is_string())?;
                            let only_known = variant.keys().all(|k| {
                                matches!(k.as_str(), "const" | "type" | "title" | "description")
                            });
                            let type_ok = variant.get("type").is_none_or(|t| t == "string");
                            (only_known && type_ok).then(|| value.clone())
                        })
                        .collect()
                });
        if let Some(values) = consts {
            object.remove(key);
            object.insert("type".into(), Value::String("string".into()));
            object.insert("enum".into(), Value::Array(values));
            break;
        }
    }
    if let Some(Value::Object(properties)) = object.get_mut("properties") {
        for value in properties.values_mut() {
            *value = enum_for_strict_validators(value.take());
        }
    }
    if let Some(items) = object.get_mut("items") {
        *items = enum_for_strict_validators(items.take());
    }
    schema
}

#[cfg(test)]
mod lazy_loading_tests {
    use super::*;

    #[test]
    fn lazy_registry_requires_an_explicit_opt_in() {
        let default_registry = ToolRegistry::new();
        assert!(!default_registry.lazy_loading_enabled());
        assert!(default_registry.is_prelude_tool("web_search"));

        let enabled_registry = ToolRegistry::new().with_lazy_loading(true);
        assert!(enabled_registry.lazy_loading_enabled());
        assert!(!enabled_registry.is_prelude_tool("web_search"));
        assert!(enabled_registry.is_prelude_tool("read_file"));

        // An explicit false restores the full-prelude behavior; a previous
        // opt-in must never leak into a newly constructed registry.
        let disabled_registry = ToolRegistry::new().with_lazy_loading(false);
        assert!(!disabled_registry.lazy_loading_enabled());
        assert!(disabled_registry.is_prelude_tool("web_search"));
    }

    /// One tool_search exchange (assistant call + result) naming `names`.
    fn tool_search_turn(
        call_id: &str,
        names: &[String],
    ) -> Vec<rightkit_agent_engine_protocol::TranscriptMessage> {
        use rightkit_agent_engine_protocol::{ToolCall, TranscriptMessage};
        vec![
            TranscriptMessage::Assistant {
                id: format!("a-{call_id}"),
                created_at: "t".into(),
                content: String::new(),
                reasoning_content: None,
                tool_calls: vec![ToolCall {
                    id: call_id.into(),
                    name: "tool_search".into(),
                    arguments_json: "{}".into(),
                }],
                pinned: false,
                origin: None,
            },
            TranscriptMessage::Tool {
                id: format!("r-{call_id}"),
                created_at: "t".into(),
                tool_call_id: call_id.into(),
                summary: serde_json::to_string(
                    &names
                        .iter()
                        .map(|n| serde_json::json!({"name": n}))
                        .collect::<Vec<_>>(),
                )
                .unwrap(),
                output: None,
                trust: None,
                is_error: false,
                process_id: None,
                pinned: false,
            },
        ]
    }

    #[test]
    fn promotion_is_monotonic_across_turn_boundaries() {
        let mut state = PromotedToolState::new();

        // Turn 1: tool_search finds `alpha`.
        let turn1 = tool_search_turn("s1", &["alpha".to_string()]);
        let events1 = state.accumulate(&turn1);
        assert_eq!(events1.len(), 1);
        assert!(state.promoted_names().contains("alpha"));

        // Turn 2: a second, unrelated tool_search call/result is the newest
        // in the window, but `alpha` must remain promoted (never demoted) —
        // this is the exact bug the `.rev().find_map(...)` predecessor had.
        let mut turn2 = turn1.clone();
        turn2.extend(tool_search_turn("s2", &["beta".to_string()]));
        let events2 = state.accumulate(&turn2);
        assert_eq!(events2.len(), 1);
        assert!(state.promoted_names().contains("alpha"));
        assert!(state.promoted_names().contains("beta"));
        assert_eq!(state.promoted_count(), 2);

        // Re-accumulating the same window is idempotent — no new events.
        assert!(state.accumulate(&turn2).is_empty());
    }

    #[tokio::test]
    async fn only_a_queried_tool_search_promotes_and_never_a_core_tool() {
        let workspace = tempfile::tempdir().unwrap();
        let ctx = crate::context::ToolContext::new(
            "s1",
            workspace.path(),
            rightkit_agent_policy::PermissionMode::Bypass,
            rightkit_agent_policy::WorkspaceTrust::Trusted,
        );
        let index = crate::tool_search::ToolSearchTool::with_defaults()
            .execute(serde_json::json!({}), &ctx)
            .await;
        let mut messages = tool_search_turn("s1", &[]);
        if let rightkit_agent_engine_protocol::TranscriptMessage::Tool { summary, .. } =
            &mut messages[1]
        {
            *summary = index.content;
        }
        let mut state = PromotedToolState::new();
        assert!(state.accumulate(&messages).is_empty());

        messages.extend(tool_search_turn(
            "s2",
            &["read_file".to_string(), "web_search".to_string()],
        ));
        state.accumulate(&messages);
        assert_eq!(state.promoted_count(), 1);
        assert!(state.promoted_names().contains("web_search"));
    }

    #[test]
    fn accumulated_ceiling_stops_growth_but_never_demotes() {
        let mut state = PromotedToolState::new();
        // Fill to the ceiling with distinct tool names in one turn.
        let names: Vec<String> = (0..MAX_ACCUMULATED_PROMOTED_TOOLS)
            .map(|i| format!("tool{i}"))
            .collect();
        let full = tool_search_turn("s1", &names);
        state.accumulate(&full);
        assert_eq!(state.promoted_count(), MAX_ACCUMULATED_PROMOTED_TOOLS);

        // One more tool, in a later turn, is refused by the ceiling — but
        // every prior promotion is still present (never demoted).
        let mut later = full.clone();
        later.extend(tool_search_turn("s2", &["one-too-many".to_string()]));
        let events = state.accumulate(&later);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].reason, "accumulated-ceiling-reached");
        assert_eq!(state.promoted_count(), MAX_ACCUMULATED_PROMOTED_TOOLS);
        assert!(!state.promoted_names().contains("one-too-many"));
        for name in &names {
            assert!(state.promoted_names().contains(name));
        }
    }

    #[test]
    fn ordering_is_canonical_and_stable_for_identical_tool_sets() {
        let registry = ToolRegistry::build_default();
        let promoted = PromotedToolState::new();
        let first = tool_defs_for_messages(&registry, &promoted);
        let second = tool_defs_for_messages(&registry, &promoted);
        assert_eq!(
            serde_json::to_vec(&first).unwrap(),
            serde_json::to_vec(&second).unwrap(),
            "identical tool sets must produce byte-identical serialization"
        );
        // Sorted by name: every adjacent pair is non-decreasing.
        let names: Vec<&str> = first
            .iter()
            .filter_map(|def| def["function"]["name"].as_str())
            .collect();
        let mut sorted = names.clone();
        sorted.sort();
        assert_eq!(names, sorted);
    }

    #[test]
    fn schema_byte_ceiling_is_a_typed_error_not_a_silent_overrun() {
        struct HugeTool;
        #[async_trait::async_trait]
        impl Tool for HugeTool {
            fn name(&self) -> &str {
                "huge_tool"
            }
            fn description(&self) -> &str {
                "huge"
            }
            fn input_schema(&self) -> serde_json::Value {
                // A single property whose description alone blows the ceiling.
                serde_json::json!({
                    "type": "object",
                    "properties": {
                        "p": {"type": "string", "description": "x".repeat(MAX_TOOL_SCHEMA_BYTES + 1024)}
                    }
                })
            }
            async fn execute(
                &self,
                _args: serde_json::Value,
                _ctx: &crate::context::ToolContext,
            ) -> crate::tool_trait::ToolResult {
                crate::tool_trait::ToolResult::ok("ok")
            }
        }

        let mut registry = ToolRegistry::new();
        registry.register(Box::new(HugeTool));
        let promoted = PromotedToolState::new();
        let result = tool_defs_for_messages_checked(&registry, &promoted);
        assert!(result.is_err());
        let error = result.unwrap_err();
        assert!(error.bytes > MAX_TOOL_SCHEMA_BYTES);
        assert_eq!(error.ceiling, MAX_TOOL_SCHEMA_BYTES);
    }

    /// CQ-11: promotion order is deterministic — independent states fed the
    /// same history agree on each name's first-promotion rank, so which tools
    /// ship never depends on HashSet iteration order.
    #[test]
    fn promotion_order_is_deterministic_across_states() {
        let names: Vec<String> = (0..8).map(|i| format!("tool{i}")).collect();
        let messages = tool_search_turn("s1", &names);

        let mut a = PromotedToolState::new();
        let mut b = PromotedToolState::new();
        a.accumulate(&messages);
        b.accumulate(&messages);
        // Within one result names are promoted in sorted order — the scan is
        // not HashSet-iteration order.
        let mut sorted = names.clone();
        sorted.sort();
        for (rank, name) in sorted.iter().enumerate() {
            assert_eq!(a.promotion_rank(name), Some(rank));
            assert_eq!(b.promotion_rank(name), Some(rank));
        }
    }

    /// CQ-11: the per-call schema cap is a recency window, not a permanent
    /// first-come lock — promotions beyond the cap still ship (the
    /// earliest-scoped age out), and re-scoping an aged-out tool restores it.
    #[test]
    fn later_promotions_enter_the_recency_window() {
        let mut state = PromotedToolState::new();
        let over_cap = MAX_SCOPED_DEFERRED_TOOL_SCHEMAS + 4;
        let names: Vec<String> = (0..over_cap).map(|i| format!("tool{i:02}")).collect();
        state.accumulate(&tool_search_turn("s1", &names));

        let scoped = state.scoped_for_request();
        assert_eq!(scoped.len(), MAX_SCOPED_DEFERRED_TOOL_SCHEMAS);
        // Sorted append order means tool04..tool19 are the most recently
        // scoped — the later names ship; the earliest four wait.
        for evicted in ["tool00", "tool01", "tool02", "tool03"] {
            assert!(
                !scoped.contains(evicted),
                "{evicted} should age out of the recency window"
            );
        }
        assert!(scoped.contains("tool19"), "latest promotions must ship");

        // A later tool_search re-scopes the starved tool — it re-enters the
        // window (evicting tool04, now the oldest) instead of starving forever.
        let mut messages = tool_search_turn("s1", &names);
        messages.extend(tool_search_turn("s2", &["tool00".to_string()]));
        state.accumulate(&messages);
        let scoped = state.scoped_for_request();
        assert!(
            scoped.contains("tool00"),
            "a re-scoped tool must re-enter the window"
        );
        assert!(
            !scoped.contains("tool04"),
            "the oldest unrescoped tool yields its slot"
        );
        // Re-scope is not a second promotion: no new event, ceiling untouched.
        let events = state.accumulate(&messages);
        assert!(events.is_empty(), "idempotent re-scan emits nothing");
        assert_eq!(state.promoted_count(), over_cap);
    }
}
