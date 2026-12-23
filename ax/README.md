# ax

`right-ax` checks what an agent meets when it uses a product: the plugin packaging, the MCP server and the command line. It is a Go module with no dependencies outside the standard library, and it builds to one binary.

```sh
right-ax ax report <repo> --artifact-root <dir>
```

Every gate ends in one of three results.

| Result | Exit code | Meaning |
|---|---|---|
| `pass` | 0 | Everything declared was inspected and held. |
| `fail` | 1 | A rule, probe, trial or case failed. |
| `unproven` | 3 | Nothing failed, and a pass could not be established. |

Exit code 2 is a usage error or an unreadable `.rightax.json`. A surface that is empty, undeclared or not inspected is `unproven`, never `pass`. `right-ax` gates and reports; it never signs off.

## Commands

| Command | What it does |
|---|---|
| `plugin init <dir>` | Scaffolds `plugin.json`, a skill, and on request `mcp.json` and hooks. |
| `plugin validate <dir>` | Layout, path safety, hooks, the skill description gate, agent-plugins 1.1.0 schemas, Antigravity `agents/*.md` and root `hooks.json`. |
| `marketplace build`, `marketplace validate` | Generates and checks a plugin marketplace from a source list. |
| `ax static <repo>` | Contract checklist over the declared surface. No tool is called. |
| `ax conformance <repo> --artifact-root <dir> [--profile mcp\|cli\|all]` | Runs the shipped MCP server and command line and checks how they behave. |
| `ax behavioral <repo> [--matrix --artifact-root <dir>]` | Scenarios: a scripted stub, or real agents with `--matrix`. |
| `ax adversarial <repo> --artifact-root <dir>` | The product's declared hostile cases against its MCP server. |
| `ax report <repo>` | Every configured gate in one scorecard: JSON, SARIF 2.1.0 or Markdown. |
| `adopt <repo>` | Infers and writes `.rightax.json`. |
| `ownership-review prepare`, `ownership-review verify` | Advisory review packets and receipts. |

The artifact root is a directory outside the source repository that holds what a user receives. Commands in the manifest name programs inside it with `${ARTIFACT_ROOT}`. A gate fails if the artifact changes while it runs.

## The manifest

`.rightax.json` has `schemaVersion: 3`. The schema is `internal/manifest/manifest.schema.json`.

```json
{
  "schemaVersion": 3,
  "surfaces": {
    "mcp": { "command": "${ARTIFACT_ROOT}/bin/server", "args": ["--stdio"], "cwd": "${ARTIFACT_ROOT}", "passEnv": [], "probeTools": [] },
    "cli": { "command": "${ARTIFACT_ROOT}/bin/tool", "commands": [{ "args": ["status"], "json": true }] }
  },
  "ax": { "scenariosDir": "ax/scenarios", "gates": { "static": "hard", "conformance": "hard" } }
}
```

A gate runs in `ax report` when `ax.gates` names it. `report-only` changes how the gate's status reads; it never hides a failure from `gateResult`.

## MCP conformance

- The server starts with an empty home directory and none of the caller's environment. `passEnv` names the variables it may keep.
- The client speaks MCP 2026-07-28 (`server/discover`, protocol version in `_meta`) and falls back to `initialize` for older servers. A modern `tools/list` result must carry `resultType`, `ttlMs` and `cacheScope`.
- `tools/list` is read to the last `nextCursor`. A list that cannot be read to its end is an error.
- Only tools that declare `annotations.readOnlyHint: true` are called. Name others in `probeTools` to opt them in. A tool that was not called is a row with status `uninspected`, and the gate is then `unproven`.
- Each probed tool gets a valid call, a call with an unknown field and a call with a missing required field. The checks cover schema enforcement, `structuredContent` against `outputSchema`, raw stack traces, and typed errors with `code`, `retryable` and `remediation`.

The schema validator covers the JSON Schema keywords tool schemas use. A schema with a keyword it does not know makes that check `unproven`.

## CLI conformance

`surfaces.cli` is checked from an empty directory with the same scrubbed environment: `--help` exits 0 and prints help on stdout, `--version` exits 0, an unknown option and an unknown command exit non-zero with a reason on stderr, and no output contains a stack trace or panic. Each entry in `commands` gets a `--help` check, and a JSON check when it sets `json: true`. Leave `commands` out and the gate is `unproven`; declare `[]` for a program with no subcommands.

## Behavioural matrix

`ax.matrix` names at least two agent adapters, at least five trials per agent, limits, and a `verifier`.

- The adapter request holds the goal, messages, initial state, allowed operations, budgets and a fresh workspace. It holds no expectations and no path to the source repository.
- After the adapter exits, the verifier command reads the workspace and returns `finalState`. The adapter's own account of the state is never used.
- Required and forbidden claims are matched as text with case and spacing ignored. An optional `judge` command decides them instead.
- The report gives `passPowerK`: the share of agent and scenario cells where every trial passed.

Without `--matrix` the scripted stub runs. It proves the harness and is `unproven` at best.

## Build and test

```sh
gate build . --workspace ax-go
```

The tests start real child processes: the test binary runs again as an MCP server (modern and legacy), a command-line program, an agent adapter, a verifier and a judge (`internal/fixture`). `right-ax` also runs its own command line through the CLI profile.

Licensed under either of [Apache-2.0](LICENSE-APACHE) or [MIT](LICENSE-MIT).
