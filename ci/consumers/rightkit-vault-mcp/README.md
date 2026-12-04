# rightkit-vault-mcp 0.1.0 registry consumer (draft, W4-04)

Standalone consumer, outside the workspace, pinning `rightkit-vault-mcp =0.1.0` exactly. It needs no other
RightKit crate: the MCP server holds no secret and authorizes nothing, so there is no policy type, connector or
transport to build here. It drives the server over its real stdio framing (`ServerHost::serve_stdio_on` on an
in-memory reader and writer) against a synthetic engine, and proves:

- `tools/list` equals `mcp-tools.json`, and no search, plaintext, generic HTTP, process or approval tool
  is offered. `mcp-tools.json` here is a byte copy of `schemas/mcp-tools.json` in the RightPass pack;
  the lane must compare the two files before it runs.
- Unknown tools are refused. Every one of the eight tools refuses an unknown field with a JSON-RPC
  invalid-params error; a missing required argument, a wrong type, a nested `params` value, a control
  character and a batch frame are refused too, and an undeclared connector parameter or a URL in place of
  an alias is an `invalid_request`.
- A seeded synthetic secret appears in no byte the server wrote. The engine's `vault.agent.call` answer carries
  it in an extra field and its result shows `[redacted]` (so the proof is not vacuous); the engine answers other
  methods with extra fields that carry it, and they are dropped; no grant ID reaches a receipt view.
- `service_call` is one engine call. The engine hears exactly the `vault.agent.call` calls the valid and the
  engine-refused frames produce, files a request only for `auth_request`, is never sent a method named
  `release`, `grants` or `receipt.record`, and is never sent a field named `secret`. A sent idempotency key is
  reported as honoured, because the engine keeps at-most-once per key.
- Only the nine `vault.agent.*` methods reach the engine, the first is `hello` with the declared principal, and no
  other call names a principal.

The secret is held and used only by the engine and is out of this consumer's reach by construction: no release
method exists, so there is nothing for this server to ask for and nothing for the synthetic engine to hand over.
The engine's own authorization, and that no method result of the engine carries a secret, are proved in the
`rightkit-vault-agent` consumer, not here.

State: in-memory engine, a fixed clock and synthetic values. No network, no files, no real user data. Run only by
the CI consumer lane.

Not covered: `DaemonEngine` and the daemon link, the OS peer binding of the principal, `AgentClient`'s
child-process launch, and the real HTTPS transport. W4-04 must be revisited if the tool definitions or the
engine method list change.
