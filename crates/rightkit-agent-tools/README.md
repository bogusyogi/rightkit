# rightkit-agent-tools (`right-ctl`)

One typed tool interface for agents over the Right Suite. A `Toolbox` registers named tools with JSON argument schemas and an effect class, and every call passes one gate: the hard exposure rules, a per-caller allowlist, argument validation, the caller's admission hook, and a journal. The crate also builds the `right-ctl` CLI on the same toolbox.

Catalog capability: `agent-tools`.

## What it owns

| Tool family | Backend | Feature |
|---|---|---|
| `<app>.*` | Each app's own control service, over `rightkit-daemon`. A shipped app hosts `health` and the commands it lists, for signed callers (`serve_public_commands`). The private `<app>-dev` entry also hosts the owner's session (`rightkit-qa-host`), which `right-ctl qa open` admits. | none |
| `desktop.*` | `rightkit-automation` (macOS accessibility tree, Windows UI Automation) | `automation` |
| `browser.*` | `rightkit-browser` (Chrome DevTools Protocol) | `browser` |
| `speech.*` | `rightkit-speech-client` (shared speech service) | `speech` | Registered for an app whose profile has `AppProfile::with_speech()` (the built-in HeardRight profile sets it); `speech_tools(suite, role)` takes the caller's `HostRole`.

Exposure rules are built in and cannot be loosened (`exposure` module). No pasteboard or paste tool can be registered or called, for any app, in snake_case, kebab-case, camelCase or PascalCase (`pasteText`, `getClipboard`). A dictation app (`AppProfile::with_dictation_rules`, set by the built-in HeardRight profile; `Toolbox::protect_dictation` for a hand-built toolbox) also refuses dictation, text-delivery and history names. Other apps keep their own `history` or `delivery` commands. A profile registered under the app name `heardright` is always sensitive and dictation-protected, whatever its flags say: it has no `eval`, `dom`, `ax`, `screenshot`, `wait` or `batch` tool (`tests/negative_gate.rs`).

## When to use it

- For an installed (release) Right Suite app, agents use the `desktop.*` family through `right-ctl`: OS accessibility (macOS Accessibility, Windows UI Automation), in the background, by process id, with no app code. Of the `<app>.*` family it answers only the public commands it lists.
- Use it when a caller needs one allowlisted, journaled tool surface across apps.

Do not use it to take foreground input or to click the screen with computer-use tools on Right Suite apps. Do not use it for dictation or text delivery; the exposure rules block those.

## Transports and agent hosts

An app is reached over one of two transports; the profile, the allowlist and the exposure rules are the same for both.

- **Pipe** (default): the `control-<app>` `rightkit-daemon` service. A release app that serves only its typed commands hosts it with `serve_commands(suite, &profile, profile.service_config(role, rank, version), handler)`; the webview methods stay QA-only.
- **Loopback HTTP** (`AppProfile::with_http`, or `RIGHT_CTL_HTTP_<APP>=ip:port[/path]` for `right-ctl`): for an app whose control surface is a local HTTP server. Wire contract `control-http v1`: `POST <path>` with `{"method","params"}`, answered `{"ok":true,"result"}` or `{"ok":false,"error":{"code","message","retryable"}}`. Only loopback addresses are accepted; a bearer token, if the app needs one, comes from a file (`RIGHT_CTL_HTTP_<APP>_TOKEN_FILE`) read on each call.

**Serving a toolbox over MCP.** With feature `mcp-provider`, `ToolboxProvider::new(Arc<Toolbox>, Caller)` is a `rightkit_mcp::ToolProvider`. `rightkit-mcp` keeps the transport (framing, versions, batching, deadline, cancellation); the toolbox keeps policy and schema. `tools/list` shows only what the caller's allowlist permits, every `tools/call` passes the toolbox's full gate, a refusal is a tool-level error with the stable `ToolError` code, and an unknown tool is `ToolNotFound`. A cancelled MCP request cancels the tool's `CancelToken`. Decision record: `docs/plans/2026-10-20-rightkit-spec-adjudication.md`, section C.

**Agent hosts are exempt from `right-ctl`'s tool surface.** An app that hosts agents and ships its own model-facing tool registry (CodeRight's `engine/crates/tools`: git, edit, exec, MCP, code mode) does not publish that registry through `right-ctl`; its tools are governed by the host's own permission engine. The pasteboard rule still holds there: the host runs `rightkit_agent_tools::exposure::forbidden` (and `forbidden_with` for a dictation app) over every tool and command name it registers and refuses a match. What `right-ctl` can reach on such an app is its control surface (`<app>.*`), over either transport.

## One exposure table

A tool spec carries a consequence class (`Consequence`: reversible, irreversible-destruction, spend, publication), `Ask` (`Never` or `Once`), a target device, the doors it is offered on (`Surface`: engine run, CLI, gateway) and the run profiles it is offered to. `exposure::ExposureTable::from_specs` builds one reviewed table from the specs registered in code; the engine's child run, the CLI and the gateway all read it, so they cannot differ. A `RunProfile` is an agent's or specialist's identity: its tool list and its own relative file, process and memory names. A description is untrusted text and grants nothing; use `ToolSpec::sanitized_description` to show it. Permanent deletion is never offered, and a spend or publication tool must ask once.

## Applicability record (M22)

Every app declares its role for the agent surface in `rightkit-mandatory.json`, tied to the real entrypoints that prove it:

```json
{ "M22": { "role": "client", "entrypoints": ["src-tauri/src/agent.rs#register_tools"] } }
```

`role` is `client` (the app calls a toolbox), `host` (the app serves agent calls), `both`, or `absent` (no agent surface, no entrypoints). For the active desktop apps, `absent` records a gap in the required headless release CLI. See [RightKit #994](https://github.com/bogusyogi/rightkit/issues/994). An entrypoint is a relative file, optionally followed by `#symbol` or `::symbol`; a bare token with no path separator or extension is a symbol and is recorded unverified. `right-release ownership-mandatory` reads and reports the record. `ApplicabilityRecord::from_manifest` parses the same record in Rust, and `missing_entrypoint_files(app_root)` checks the file entrypoints on disk. The record is report-only and grants no agent capability.

## Completed-call journal

Use `CompletedCallJournal` for the single v1 record written when a CLI call finishes. The app supplies its state root and schema identifier. The journal appends to `cli-journal.jsonl`, rotates at 1 MiB and retains four predecessors. A lock or write failure returns an error so the app can preserve the call's original exit status. Supply only metadata from the command contract and content-free caller and request labels.

## Cargo features

| Feature | Default | Pulls in | Adds |
|---|---|---|---|
| `automation` | yes | `rightkit-automation` | `desktop.*` tools |
| `browser` | yes | `rightkit-browser`, `tokio` (`rt-multi-thread`, `time`) | `browser.*` tools |
| `speech` | yes | `rightkit-speech-client` | `speech.*` tools |

## Usage

Illustrative CLI calls. Tool names and argument keys match `src/backends/desktop.rs`:

```sh
echo '[{"tool":"desktop.apps","args":{}}]' | right-ctl run
echo '[{"tool":"desktop.snapshot","args":{"pid":1234}}]' | RIGHT_CTL_DESKTOP_ALLOW=dev.orthic.cockpit.hub right-ctl run
# act on an element from that snapshot (snapshot id and #id come from desktop.snapshot)
echo '[{"tool":"desktop.act","args":{"snapshot":"<snapshot id>","element":"#e2248d6f4","action":{"kind":"press"}}}]' | RIGHT_CTL_DESKTOP_ALLOW=dev.orthic.cockpit.hub right-ctl run
echo '[{"tool":"desktop.screenshot","args":{"pid":1234,"path":"/abs/out.png"}}]' | RIGHT_CTL_DESKTOP_ALLOW=dev.orthic.cockpit.hub right-ctl run
```

## Driving an app: send the whole sequence in one call

A single `right-ctl <app> <method>` call is one round trip, and an agent that issues one command per step spends most of its time on process starts and model turns, not on the app. Drive an app by sending the whole sequence at once, in either of two ways:

- `right-ctl run` takes a JSON array of tool calls on stdin and runs them in one session, stopping at the first failure.
- The in-app `batch` method takes `steps:[{method,params}]` and runs them inside the app in one round trip, stopping at the first failure. Each step is still checked against the caller's allowlist and effect gate; a method the app's profile does not expose cannot ride in a batch.

```sh
right-ctl run <<'JSON'
[{"tool":"demo.batch","args":{"steps":[
  {"method":"click","params":{"x":120,"y":40}},
  {"method":"type","params":{"text":"hello"}},
  {"method":"wait","params":{"js":"return document.title==='Done';","timeoutMs":5000}},
  {"method":"screenshot","params":{"inline":true}}]}}]
JSON
```

A quoted heredoc (`<<'JSON'`) keeps single quotes inside the JavaScript intact; inside a single-quoted `echo '...'` they end the string.

Use `wait` (one call that waits in the page until a JavaScript function body returns something truthy) instead of polling `eval`, and `screenshot` with `inline:true` to get the PNG as base64 in the reply instead of a file to read. Input events are sent back to back; pass `paceMs` on `click`, `drag`, `key` or `type` only for a page that needs real time between events.

Other CLI modes from the usage text: `right-ctl --list` (live services), `right-ctl <app> --tools` (JSON tool schemas for that app), `right-ctl <app> <command> [args]`, and `right-ctl run` (one session, so snapshot ids stay valid across a JSON array of calls).

## Desktop tools

- `desktop.status`, `desktop.apps`, `desktop.windows`: observe. No allowlist needed.
- `desktop.snapshot`: accessibility outline with stable `#ids`.
- `desktop.act`: `action.kind` is `press`, `focus`, `set_value`, `type_text`, `keys`, `click`, `scroll` or `menu_press`. Risky actions need `confirm`.
- `desktop.screenshot`: per-window, redacted, absolute path.
- `desktop.launch`, `desktop.terminate`: launch or quit an allowlisted app.
- `desktop.lease_acquire`, `desktop.lease_status`, `desktop.lease_release`: exclusive input lease.

Actions touch only apps named in `RIGHT_CTL_DESKTOP_ALLOW` (comma-separated bundle ids, read per call). Input escalates through tiers: semantic accessibility action, in-app, then per-pid events. `desktop.act` accepts `semantic`, `in_app` or `targeted` as `max_tier` (default `targeted`). `foreground` is not in the tool's schema, so the toolbox gate refuses it as `invalid_arguments` before the tool runs; the tool itself also refuses it with `ERR_NOT_ALLOWED` (`src/backends/desktop.rs:38-48`) when called without the gate. Agents cannot reach foreground input through this interface either way (`tests/desktop_tools.rs`).

## Exit codes

| Code | Meaning |
|---|---|
| 0 | OK |
| 1 | Tool error |
| 2 | Usage or invalid arguments, or unknown tool |
| 3 | Refused by exposure, allowlist or admission |

Results go to stdout as JSON. Errors go to stderr as `{"error":{code,message,retryable}}`.

## Installation and permissions

`rightkit/scripts/install-right-ctl.sh` builds and installs `right-ctl` into the managed agent-bin. `desktop.status` reports whether macOS Accessibility and Screen Recording are granted. If either is false, grant it in System Settings, Privacy & Security. The install script signs with a stable identifier so the grants survive rebuilds (`rightkit/scripts/install-right-ctl.sh:4-5`).

## Platform support

Desktop tools need macOS Accessibility or Windows UI Automation. The `desktop.*` tools drive the real OS backends in `rightkit-automation`; see that crate's README for its status.

## Version and changes

Published version: see [INDEX.md](../../INDEX.md). Changes are listed in [CHANGELOG.md](CHANGELOG.md).
