# Changelog

## 0.4.0

- Fix: `ownership-review prepare` finds the catalog at `packages/release/rightkit-ownership.json` when the repository is rightkit itself, or under `rightkit/` in the workspace, and its cap is 480 KiB (was 96 KiB, below the 343 KB catalog). Before, no packet could be built for the rightkit repository.
- Fix: in the rightkit repository itself the packet now includes the changed packages' API documents.

`right-ax` is now a Go program. The npm package `@rightkit/ax` stops at 0.3.2 and its source is removed from RightKit; there is no JavaScript import surface any more.

Breaking:

- `.rightax.json` is `schemaVersion: 3`. A version 2 file is refused with exit 2 and a message that names the version. `surfaces.mcp.cwd` must be `${ARTIFACT_ROOT}`; `ax.matrix` requires `verifier`; adapter `id`, `model` and `version` are printable ASCII.
- Results are `pass`, `fail` or `unproven`, with exit codes 0, 1 and 3. A gate that inspected nothing no longer passes: zero tools, tools that were not probed, undeclared CLI subcommands, a stub behavioural run and a schema the validator cannot fully read are all `unproven`.
- `ax conformance` calls only tools that declare `readOnlyHint: true`, plus those named in `surfaces.mcp.probeTools`.
- MCP servers, CLI programs, adapters, verifiers and judges start with an empty home directory and none of the caller's environment. `passEnv` passes named variables through.
- Behavioural adapters get a blind request (schema version 2) and a separate verifier reads the final state.
- `plugin init` writes `repository` as a string and a closed `author` object, as agent-plugins 1.1.0 requires.
- `adopt` refuses a `--serve-arg` path that leaves the artifact root, and reads a string `bin` in `package.json` as the program.
- Not carried over: the `plugin/portable-core` module and `runBlockingCapabilityProbe`. Neither had a command or a caller.

Added:

- `ax conformance --profile mcp|cli|all` and the CLI conformance profile (`surfaces.cli`).
- MCP 2026-07-28: `server/discover`, protocol version in `_meta`, the required `tools/list` fields, error `-32022`. Older servers are reached through `initialize`. Lists are paged to the last `nextCursor`.
- Typed-error contract check: `code`, `retryable`, `remediation`.
- Stack-trace detection for Go, Python and Rust as well as JavaScript.
- Behavioural matrix: external `verifier`, optional `judge`, token budget check, `passPowerK`.
- `plugin validate`: agent-plugins 1.1.0 schemas pinned by digest, Antigravity `agents/*.md` and root `hooks.json`.
- `ax report` lists every reason a result is `unproven`.

Earlier versions: the changelog of `@rightkit/ax` on npm.
