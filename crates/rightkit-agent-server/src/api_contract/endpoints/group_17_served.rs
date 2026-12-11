use super::ApiEndpoint;

macro_rules! endpoint {
    ($method:literal, $path:literal, $summary:literal) => {
        ApiEndpoint {
            method: $method,
            path: $path,
            summary: $summary,
        }
    };
}

/// Routes the router mounted that the contract did not list (rightkit#2201). The test in
/// `served_routes_check.rs` reads the router's `.route(...)` calls and fails for any route missing
/// from the contract, so a new route must land here or in another group.
pub(super) const ENDPOINT_GROUP_17_SERVED: [ApiEndpoint; 101] = [
    endpoint!("GET", "/accounts", "List the provider accounts"),
    endpoint!("POST", "/accounts/api-key", "Add an API-key account"),
    endpoint!(
        "DELETE",
        "/accounts/api-key/{provider}/{slug}",
        "Remove an API-key account"
    ),
    endpoint!(
        "GET",
        "/accounts/selection",
        "Read the account selection for this project and session"
    ),
    endpoint!(
        "PUT",
        "/accounts/session/{session_id}",
        "Choose a session's account"
    ),
    endpoint!(
        "PUT",
        "/accounts/project-default",
        "Choose the project's default account"
    ),
    endpoint!(
        "POST",
        "/provider-keys/{provider}/test",
        "Test a provider key"
    ),
    endpoint!(
        "GET",
        "/health/machine/status",
        "Read machine runtime status (alias of /machine/status)"
    ),
    endpoint!(
        "GET",
        "/health/machine/info",
        "Read machine runtime info (alias of /machine/info)"
    ),
    endpoint!(
        "GET",
        "/diagnostics/denials",
        "List recent permission denials"
    ),
    endpoint!(
        "POST",
        "/internal/takeover",
        "Ask the running daemon to stop so another can take over"
    ),
    endpoint!(
        "GET",
        "/context/discovery",
        "Read the capability discovery for context"
    ),
    endpoint!("GET", "/delivery/forges", "List the delivery forges"),
    endpoint!(
        "GET",
        "/memory/consolidation-status",
        "Read memory consolidation status"
    ),
    endpoint!("POST", "/adapt/proposals/apply", "Apply an adapt proposal"),
    endpoint!("GET", "/clients", "List attached clients"),
    endpoint!("POST", "/clients", "Attach a client"),
    endpoint!("DELETE", "/clients/{id}", "Detach a client"),
    endpoint!(
        "POST",
        "/clients/{id}/heartbeat",
        "Record a client heartbeat"
    ),
    endpoint!(
        "POST",
        "/fs/watch/{client_id}",
        "Start a file-system watch for a client"
    ),
    endpoint!(
        "DELETE",
        "/fs/watch/{client_id}/{watch_id}",
        "Stop a file-system watch"
    ),
    endpoint!(
        "GET",
        "/fs/watch/{client_id}/{watch_id}/poll",
        "Poll a file-system watch for changes"
    ),
    endpoint!(
        "POST",
        "/execution/processes/{id}/attach",
        "Attach to an execution process's terminal lease"
    ),
    endpoint!(
        "POST",
        "/execution/processes/{id}/detach",
        "Detach from an execution process's terminal lease"
    ),
    endpoint!(
        "POST",
        "/execution/processes/{id}/ack",
        "Acknowledge execution process output"
    ),
    endpoint!(
        "GET",
        "/runtime/admission-trace",
        "Read the runtime admission trace"
    ),
    endpoint!(
        "GET",
        "/runtime/finetuning/export",
        "Export fine-tuning data"
    ),
    endpoint!(
        "GET",
        "/runtime/process-topology",
        "Read the runtime process topology"
    ),
    endpoint!(
        "GET",
        "/runtime/resource-metrics",
        "Read runtime resource metrics"
    ),
    endpoint!("POST", "/runtime/skills/synthesize", "Synthesize a skill"),
    endpoint!("POST", "/runtime/soak", "Run a soak benchmark"),
    endpoint!(
        "POST",
        "/qualification/matrix/run",
        "Run the qualification matrix"
    ),
    endpoint!(
        "POST",
        "/schedules/{id}/event",
        "Admit an event to a schedule"
    ),
    endpoint!("GET", "/provider-extensions", "List provider extensions"),
    endpoint!("GET", "/sessions/{id}/plugins", "List a session's plugins"),
    endpoint!(
        "DELETE",
        "/sessions/{id}/plugins",
        "Clear a session's plugins"
    ),
    endpoint!(
        "POST",
        "/sessions/{id}/plugins/{pluginId}/enable",
        "Enable a plugin in a session"
    ),
    endpoint!(
        "POST",
        "/sessions/{id}/plugins/{pluginId}/disable",
        "Disable a plugin in a session"
    ),
    endpoint!("GET", "/sessions/{id}/agents", "List a session's agents"),
    endpoint!("POST", "/sessions/{id}/kill", "Kill a session"),
    endpoint!(
        "POST",
        "/sessions/{id}/credential-request",
        "Answer a session's credential request"
    ),
    endpoint!(
        "POST",
        "/sessions/{id}/resolve-elicitation",
        "Answer a session's elicitation"
    ),
    endpoint!(
        "POST",
        "/sessions/{session_id}/external-observations",
        "Submit external observations to a session"
    ),
    endpoint!(
        "GET",
        "/sessions/{session_id}/tasks",
        "List a session's tasks"
    ),
    endpoint!(
        "POST",
        "/sessions/{session_id}/tasks",
        "Create a session task"
    ),
    endpoint!(
        "GET",
        "/sessions/{session_id}/tasks/ready",
        "List a session's ready tasks"
    ),
    endpoint!(
        "GET",
        "/sessions/{session_id}/tasks/blocked",
        "List a session's blocked tasks"
    ),
    endpoint!(
        "GET",
        "/sessions/{session_id}/tasks/{id}",
        "Read a session task"
    ),
    endpoint!(
        "PATCH",
        "/sessions/{session_id}/tasks/{id}",
        "Update a session task"
    ),
    endpoint!(
        "POST",
        "/sessions/{session_id}/tasks/{id}/active",
        "Mark a session task active"
    ),
    endpoint!(
        "POST",
        "/sessions/{session_id}/tasks/{id}/done",
        "Mark a session task done"
    ),
    endpoint!(
        "POST",
        "/sessions/{session_id}/tasks/{id}/failed",
        "Mark a session task failed"
    ),
    endpoint!(
        "POST",
        "/sessions/{session_id}/tasks/{id}/cancel",
        "Cancel a session task"
    ),
    endpoint!(
        "POST",
        "/sessions/{session_id}/tasks/{id}/owner",
        "Assign a session task's owner"
    ),
    endpoint!(
        "POST",
        "/sessions/{session_id}/tasks/{id}/reorder",
        "Reorder a session task"
    ),
    endpoint!("GET", "/workflows", "List workflows"),
    endpoint!("POST", "/workflows", "Create a workflow"),
    endpoint!("GET", "/workflows/{id}", "Read a workflow"),
    endpoint!(
        "GET",
        "/workflows/{id}/versions",
        "List a workflow's versions"
    ),
    endpoint!(
        "POST",
        "/workflows/{id}/versions/{version_id}/validate",
        "Validate a workflow version"
    ),
    endpoint!(
        "POST",
        "/workflows/{id}/versions/{version_id}/publish",
        "Publish a workflow version"
    ),
    endpoint!("POST", "/workflows/{id}/runs", "Start a workflow run"),
    endpoint!(
        "GET",
        "/workflows/{id}/triggers",
        "List a workflow's triggers"
    ),
    endpoint!(
        "POST",
        "/workflows/{id}/triggers",
        "Create a workflow trigger"
    ),
    endpoint!("GET", "/workflow-triggers/{id}", "Read a workflow trigger"),
    endpoint!(
        "PATCH",
        "/workflow-triggers/{id}",
        "Update a workflow trigger"
    ),
    endpoint!(
        "DELETE",
        "/workflow-triggers/{id}",
        "Delete a workflow trigger"
    ),
    endpoint!(
        "GET",
        "/workflow-triggers/{id}/occurrences",
        "List a workflow trigger's occurrences"
    ),
    endpoint!(
        "POST",
        "/workflow-triggers/{id}/occurrences",
        "Admit a workflow trigger occurrence"
    ),
    endpoint!(
        "GET",
        "/occurrences/{id}",
        "Read a workflow trigger occurrence"
    ),
    endpoint!("GET", "/approvals/{id}", "Read a workflow approval"),
    endpoint!("GET", "/effects/{id}", "Read a workflow effect"),
    endpoint!("GET", "/attempts/{id}", "Read a workflow attempt"),
    endpoint!("GET", "/runs", "List workflow runs"),
    endpoint!("GET", "/runs/{id}", "Read a workflow run"),
    endpoint!("GET", "/runs/{id}/journal", "Read a workflow run's journal"),
    endpoint!(
        "GET",
        "/runs/{id}/node-states",
        "Read a workflow run's node states"
    ),
    endpoint!(
        "GET",
        "/runs/{id}/attempts",
        "List a workflow run's attempts"
    ),
    endpoint!(
        "GET",
        "/runs/{id}/evidence",
        "List a workflow run's evidence"
    ),
    endpoint!("GET", "/runs/{id}/effects", "List a workflow run's effects"),
    endpoint!("POST", "/runs/{id}/cancel", "Cancel a workflow run"),
    endpoint!("POST", "/runs/{id}/pause", "Pause a workflow run"),
    endpoint!("POST", "/runs/{id}/resume", "Resume a workflow run"),
    endpoint!("POST", "/runs/{id}/approve", "Approve a workflow run"),
    endpoint!("GET", "/runs/{id}/events", "Stream a workflow run's events"),
    endpoint!("GET", "/workflow-inbox", "List the workflow inbox"),
    endpoint!(
        "POST",
        "/workflow-inbox/{id}/decision",
        "Decide a workflow inbox item"
    ),
    endpoint!("GET", "/workflow-imports", "List workflow imports"),
    endpoint!("POST", "/workflow-imports", "Submit a workflow import"),
    endpoint!(
        "POST",
        "/workflow-imports/{id}/review",
        "Review a workflow import"
    ),
    endpoint!(
        "GET",
        "/workflow-optimizations",
        "List workflow optimizations"
    ),
    endpoint!(
        "POST",
        "/workflow-optimizations",
        "Create a workflow optimization"
    ),
    endpoint!(
        "POST",
        "/workflow-optimizations/{id}/promote",
        "Promote a workflow optimization"
    ),
    endpoint!(
        "POST",
        "/workflow-optimizations/{id}/monitor",
        "Monitor a workflow optimization"
    ),
    endpoint!(
        "POST",
        "/workflow-optimizations/{id}/rollback",
        "Roll back a workflow optimization"
    ),
    endpoint!(
        "GET",
        "/workflow-interop/mcp/tasks",
        "List workflow MCP tasks"
    ),
    endpoint!(
        "POST",
        "/workflow-interop/mcp/tasks",
        "Create a workflow MCP task"
    ),
    endpoint!(
        "GET",
        "/workflow-interop/mcp/tasks/{id}",
        "Read a workflow MCP task"
    ),
    endpoint!(
        "PATCH",
        "/workflow-interop/mcp/tasks/{id}",
        "Update a workflow MCP task"
    ),
    endpoint!(
        "DELETE",
        "/workflow-interop/mcp/tasks/{id}",
        "Cancel a workflow MCP task"
    ),
    endpoint!(
        "GET",
        "/openapi.json",
        "Read the workflow API's OpenAPI document"
    ),
];
