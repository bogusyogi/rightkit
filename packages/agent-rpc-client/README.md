# @rightkit/agent-rpc-client

Thin clients for an agent binary's `rpc` mode (JSON-RPC 2.0, one record per line, over stdio), the mode `rightkit-agent-server` serves. No dependencies.

| Client | Where | Needs |
|---|---|---|
| Node | `import { AgentRpc, AgentRpcError } from "@rightkit/agent-rpc-client"` | Node 18+ |
| Python | `python/agent_rpc.py` in the package (`AgentRpc`, `AgentRpcError`) | Python 3, standard library |

Pass the binary to run. `name` sets how error messages refer to it (default `agent`).
