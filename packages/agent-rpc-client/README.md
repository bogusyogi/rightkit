# @rightkit/agent-rpc-client

Thin clients for an agent binary's `rpc` mode (JSON-RPC 2.0, one record per line, over stdio), the mode `rightkit-agent-server` serves. No dependencies.

| Client | Where | Needs |
|---|---|---|
| Node | `import { AgentRpc, AgentRpcError } from "@rightkit/agent-rpc-client"` | Node 18+ |
| Python | `python/agent_rpc.py` in the package (`AgentRpc`, `AgentRpcError`) | Python 3, standard library |

Pass the binary to run. `name` sets how error messages refer to it (default `agent`).

- `close()` bounds `shutdown` and process exit under one deadline (`{ timeoutMs }` in Node, `timeout` seconds in Python; default 10 s), force-killing an unresponsive child and settling pending requests.
- Python dispatches `on_event` and `on_expired` on an ordered worker thread (`notification_queue_size`, default `1024`) so callbacks can safely call client methods. Event history is bounded by `max_events` (default `1000`, `0` for callback-only, `None` for unbounded) and `max_raw_lines` (default `0`, `None` for unbounded).
