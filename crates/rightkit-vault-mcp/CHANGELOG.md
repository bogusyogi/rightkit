# Changelog

## 0.5.0

- MCP `2026-07-28`: `server/discover`, stateless requests, `resultType`, `ttlMs` / `cacheScope`. Earlier revisions still served.
- Tool definitions are pinned by hash; `tools/list` carries each hash, and `AgentClient` checks them.
- `--key <file>`: each request after `hello` is signed with the agent's key. `AgentClient::launch_signing`, `AgentServerConfig::with_key`.
- Grant tools over `vault.grant.*`: `grant_request`, `grant_list`, `grant_show`, `grant_proxy`, `grant_token`, `grant_run`, `grant_fill`. `ToolOutcome` carries what a grant gives; `EngineFailure` gains `Unsigned`, `Suspended`, `RepairRequired`, `OutsideGrant`, `NoFiller` and `Upstream`.
- **Breaking:** removed the `browser_login` and `ssh_sign` tools (the engine answered both `unavailable`), with `BrowserLogin`, `SshSign`, `ToolOutcome::signature` and their methods in `AGENT_METHODS`.
- **Breaking:** `build_host` returns `AgentServer`, not `rightkit_mcp::ServerHost`.

## 0.4.0

- **Breaking:** the server reads the pairing's capability token from `RIGHTKIT_VAULT_MCP_TOKEN`, removes it from its environment and sends it at `hello`. A token on the command line is refused. Without one the engine (`rightkit-vault-agent` 0.3.0) refuses with `token_required`; an older pairing answers `re_pair_required`.
- **Upgrade:** a harness must be re-paired and must set the variable for the server process. `AgentClient` does this from `SessionDeclaration::with_token`.
- New `TOKEN_ENV`, `SessionDeclaration::with_token`, `EngineFailure::{TokenRequired, RePairRequired}`.

## 0.3.0

- **Breaking:** removed the hardcoded `SERVER_NAME` constant and product-specific text from server instructions; no app name remains in the crate.
- **Breaking:** `AgentServerConfig::new`, `Program` (`server_name` field), and `AgentClient::{launch, launch_with}` now take the app's MCP server name explicitly.

## 0.2.0 (unpublished)

- Fixed: the engine's answers are no longer rewritten. `confirmed_per_call`, `unknown_outcome`, `too_many_keys`, `repair_required` and `user_required` pass through; an `unknown_outcome` receipt or call no longer reads as `transport_failure`; the owner's halt answers `denied` / `halted` and a refused request rate `unavailable` / `rate_limited`. The server instructions say what to do with them. Written, not compiled.
- **Breaking:** `ToolStatus` gains `UnknownOutcome`; `EngineFailure` gains `Halted` and `RateLimited`.
- **Breaking:** requires `rightkit-mcp` 0.11; its `ToolDescriptor`, `ToolResult`, `ClientOptions` and `ServerHost` are in the public API.
- Additive. The host flag of an MCP server is read here, so a server program no longer parses it.
- Additive. `run_program` is the whole server program: the app passes its names and suite. With the new `broker` feature, `--broker` serves through a workload machine's broker.

## 0.1.0

- First release (RightPass W4-04). A stdio MCP server (`serve_stdio`, `build_host`) with exactly the eight tools of `schemas/mcp-tools.json`, typed input schemas served verbatim, the tool names pinned, an admission hook that refuses any other name, strict frame validation, batches refused, frames bounded.
- `service_call` is one engine call, `vault.agent.call`: the engine runs the connector gateway in its own process (`policy::authorize` on the planned host, method and canonical path, the credential read and used inside the engine only after an allow, the receipt recorded there) and answers with the redacted result. Approval-required calls are filed by the engine, whose request ID `auth_status` polls. This crate has no connectors dependency, holds no credential and has no method that returns one (no `release`, no `grants`, no `receipt.record`). Answers are `ToolOutcome` values (status, IDs, fixed codes, redacted connector output, receipt view); engine answers are parsed into typed, bounded fields and unknown fields are dropped.
- `EngineLink` and `DaemonEngine`: the link to the engine over `rightkit-daemon` with the host verified before the first byte, a fixed list of nine agent methods (none approves, none releases a credential), one engine session per connection.
- Session identity: each session declares one principal, the engine binds it to the connection's OS peer; no tool takes a principal; no approval tool exists.
- `AgentClient`: a thin Rust SDK over `rightkit-mcp`'s stdio client, with typed requests, a check that the started server offers exactly the pinned tools.
- Proven by the registry consumer recipe (`ci/consumers/rightkit-vault-mcp`), offline: tool list equality with `mcp-tools.json`, refusal of unknown tools and unknown fields, and no seeded synthetic secret in any tool result, and no engine method that could return one. The engine's own authorization, receipts and the same canary check on every `vault.agent.*` method are proved by the engine-side consumer (`rightkit-vault-agent`). No unit tests, per the 2026-11-03 rule.
- Removed before release: `AgentServerConfig::transport`, `VaultToolProvider::with_transport`, `ToolStatus::from_receipt`, `VaultMcpError::Connectors` and the `rightkit-vault-connectors`, `rightkit-password-vault`, `getrandom` and `zeroize` dependencies; the `release`, `grants` and `receipt.record` engine methods.
