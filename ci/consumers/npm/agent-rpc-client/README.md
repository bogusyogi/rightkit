# @rightkit/agent-rpc-client npm consumer (draft, npm.@rightkit/agent-rpc-client)

Packed-archive consumer for `@rightkit/agent-rpc-client` 0.1.0 (workspace version). Recipe ID: `agent-rpc-client-stdio-session-consumer`. The unit is installed only from the sealed `file:` archive. The reviewed closure has no dependencies: the package declares none and imports only Node built-ins.

Surface (exact `exports` keys): `.`, which resolves to `src/index.mjs` (types `src/index.d.ts`), and `./python`, the file `python/agent_rpc.py`.

The client starts `<binary> rpc ...`. The consumer passes Node as the binary and a working directory that holds a script named `rpc`, so the client's own launch line runs a stand-in agent that speaks JSON-RPC 2.0, one record per line.

Scenarios (7):

1. Installed manifest bound to the archive (name and version, `type: module`, the two exports, no dependencies and no bin), the exact module export surface (`AgentRpc`, `AgentRpcError`), and the Python client and type declarations present in the install.
2. The constructor refuses a missing binary; `initialize` sends the approvals capability; lines that are blank, not JSON, answers nobody asked for and unknown notifications are ignored; `--approval-timeout-secs` comes right after `rpc` and before the caller's arguments.
3. `ping`, `prompt`, `abort` and `request`: answers are matched by id under concurrency, a request without params sends no `params` field, an error answer rejects with an `AgentRpcError` (`name`, `code`, `rpcMessage`, `message`), and the session continues after it.
4. `event` notifications reach the `event` listener (an empty object when the agent sends no params) and `approval/expired` reaches `approval-expired`.
5. Approval decisions: no handler, a boolean, a promise, an object with `remember` of `session` or `project`, an unknown `remember` value (dropped), a refusal with `remember` (not remembered), a handler that throws and one that returns `null` (both refuse). The handler receives the request the agent sent.
6. A process that exits fails every pending request and every later one with code `-32000` and a message that names the agent; `close` returns the exit code, twice.
7. A binary that cannot start: the first request rejects with an `AgentRpcError` that names the agent, `close` returns 1, and later requests are refused.

The stand-in agent is written to a private temporary directory under the OS temp directory and removed at the end; nothing is written inside the install. About twenty short child processes of Node are started. No network, no credentials, no user data.

Not covered: the Python client's behaviour (the consumer only checks the file is shipped), the ten-second kill in `close` for an agent that ignores `shutdown`, the `approval-respond-failed` and `shutdown-failed` events, and a real `rightkit-agent-server`.
