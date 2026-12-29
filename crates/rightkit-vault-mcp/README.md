# rightkit-vault-mcp

The agent surface of a RightKit vault: a typed-tools-only MCP server over stdio, and a thin Rust SDK that calls the same tools. An agent can use a credential. It can never read one.

**Status: unreviewed.** No independent security review has been done. Use synthetic credentials until one has passed.

## What it does

- `serve_stdio(AgentServerConfig)` / `build_host`: an MCP server with exactly the tools of `schemas/mcp-tools.json` (embedded in `src/mcp-tools.json`, served verbatim by `tools/list`). The set of names is pinned: `list_services`, `auth_request`, `auth_status`, `service_call`, `browser_login`, `cancel_request`, `receipt_get`, `ssh_sign`. A definition file with another tool does not load, and an admission hook refuses any name outside the set.
- **No vault search, no generic HTTP, no process tool, no clipboard, no approval tool, no plaintext read.**
- Each tool checks its arguments against its own `inputSchema` first (unknown property, missing required, wrong type: refused with `-32602`), then by kind (aliases, task and request IDs, actions: `A-Z a-z 0-9 . _ : -`; targets: no space, 512 bytes; text: no control character). `params` is flat: strings, integers, booleans.
- `service_call` is one engine call, `vault.agent.call`. The engine runs the connector gateway in its own process: it plans the request, runs `policy::authorize` on the exact host, method and canonical path with its own clock and grants, reads the credential field out of the unlocked vault only after an allow, sends the request, and answers with the allow-listed, redacted result and a receipt id. An approval-required call sends nothing; the engine files the pending request itself and returns its ID for `auth_status`.
- Every answer is a `ToolOutcome`: `status`, IDs, an error code from a fixed set, and at most the connector's allow-listed redacted `result`, a `ReceiptView`, a service list or a signature. The engine's answers are parsed into types that name the kept fields (a field this crate does not name is dropped), strings are bounded, and a receipt view is refused unless it is this principal's.
- This crate holds no credential, ever. There is no engine method that returns one (no `release`), so there is nothing here to search an answer for: the credential is read, used and redacted inside the engine process, which searches its own answers for it by value before they leave.
- Receipts never carry a grant ID (a grant ID is a capability).
- `AgentClient`: the SDK. It starts the server executable, verifies it offers exactly the pinned tools, and wraps each tool in a typed method. It has no way to name a principal beyond the launch declaration and no method that reads or approves.

## Identity: who is asking

The session declares one principal (`SessionDeclaration`, passed to the server as `--principal <id> [--harness <name>]`). That is a claim and carries no authority. The first call on each engine connection is `vault.agent.hello`; the engine checks that the principal is paired and active and that the OS peer on the connection (executable, signer, user) is the one the pairing names, and binds the principal to that connection. No tool takes a principal, so an agent cannot name another. The engine's agent endpoint has no approval method and `AGENT_METHODS` has none, so an agent can never approve its own request; the owner approves in the trusted UI. The stdio side of MCP gives this crate no peer to bind to (the harness that spawned it is the only reader), so the binding is made at the engine, where the OS can name the peer.

## Engine methods

The engine hosts all state: keys, grants, the principal pairing, the approval queue, the connector gateway, the audit log. This crate calls these methods on its agent endpoint (the `hello` app label the engine maps to exactly this list), and no others:

| Method | Params | Answer |
| --- | --- | --- |
| `vault.agent.hello` | `principal_id`, `harness?`, `client` | `principal_id`, `display_name?`, `status` |
| `vault.agent.services` | `filter?` | `services[{alias, connector, actions[], expires_at?}]` |
| `vault.agent.call` | `service`, `action`, `args?`, `task_id`, `idempotency_key?` | `status`, `request_id?`, `result?{value, truncated, http_status}`, `receipt_id?`, `error_code?`, `expires_at?` |
| `vault.agent.request` | `service`, `operation`, `target?`, `task_id`, `reason`, `duration_seconds?` | `request_id`, `status`, `expires_at?`, `receipt_id?` |
| `vault.agent.request.status` | `request_id` | `status`, `request_id?`, `expires_at?` |
| `vault.agent.request.cancel` | `request_id` | `status` |
| `vault.agent.receipt` | `receipt_id` | a `ReceiptView` |
| `vault.agent.browser_login` | `service`, `session`, `task_id`, `reason` | `status`, `request_id?` |
| `vault.agent.ssh_sign` | `key`, `request_id`, `task_id` | `status`, `request_id?`, `signature?` |

There is no method that returns a credential, no grants method and no receipt-writing method: the engine decides, uses and records. An agent never sends a `plan` or a host. The engine re-checks everything it is told. In particular `vault.agent.call` runs `policy::authorize` for the connection's bound principal, on the engine's own grants and clock, for the host, method and canonical path the engine itself planned; it spends one use of the grant before sending and writes the receipt; it files the pending request itself when no grant allows the call, and de-duplicates it by plan hash; it limits each principal's request rate and pending queue; and it runs a call at most once per `idempotency_key`. An unknown alias and an alias outside the principal's pairing both answer `denied`.

## Which principal a session is

`--principal` names the pairing; the capability token proves it. Pairing returns the token once. Start the server with it in
`RIGHTKIT_VAULT_MCP_TOKEN` (`TOKEN_ENV`), or use `SessionDeclaration::with_token` with `AgentClient`. The server removes the
variable from its own environment at once, sends the token at `hello`, and refuses one on the command line. The engine
requires the paired program, the OS user and the token.

A harness needs `rightkit-vault-mcp` 0.4.0 or later and a pairing made by `rightkit-vault-agent` 0.3.0 or later. Without a
token a call answers `token_required`; a pairing made earlier answers `re_pair_required` until the owner pairs it again.

Limits: the token keeps one agent from declaring itself another. It does not protect against code that can read the
harness's own memory, environment or configuration, so keep it where only that harness reads it.

## Link to the engine

`DaemonEngine` connects through `rightkit-daemon` with `Client::connect_expecting`: the OS names the process on the listening end and its executable must be the one `EngineOptions` expects, before the first byte is written. It sends only `AGENT_METHODS`, keeps no engine message (a failure is one of a fixed set), ties the engine session to one connection (a reconnect is a new generation and says hello again), and ignores the environment for the suite root unless a QA build opts in.

## What it does not do

- It does not hold grants, resolve an alias, plan or send a request, decrement a budget, approve, or read the vault. The engine does.
- It does not replay results. `idempotency_key` is validated and sent; the engine runs a call at most once per key and answers a repeat with `duplicate_key` and the first receipt, and the answer says `idempotency_honoured: true`. An ambiguous outcome of a mutating call (a receipt that never reported back reads `transport_failure`) goes to the owner.
- It does not implement browser login or SSH signing; it forwards to the engine methods that will (W4-07, W4-06). Until then the engine answers both `unavailable`.
- It cannot leak a credential it never has. The engine process is the only holder; no pipe between this crate and the engine carries one, in either direction. What an agent can still do is what the grant allows: a signed-in session, or an approved mutating call, is the owner's decision.
- It does not offer a remote MCP endpoint. A relay on Workers would carry these same calls to the owner's device and hold no key.

State: no thread, timer or listener of its own. The stdio server runs on the caller's thread; the engine link holds one connection.
