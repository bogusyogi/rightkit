# Cutting the dependency cycle in `rightkit-tauri-shell`

Status: proposal for #3704's remainder. Nothing here is built or compiled.

## Problem

27 modules plus `ShellState` form one dependency cycle of 40,847 lines: `update`, `host`, `devtools`, `windows`,
`lifecycle`, `surface`, `engine`, `preview`, `overlay_host`, `watchdog`, `commands`, `idle`, `menu`,
`window_state` and others. A cycle cannot cross a crate boundary, and the cap is 19,500 lines a crate.
Removing `ShellState` alone leaves 36,903 lines, so moving the state type is not enough.

## Edges to invert

A greedy search over the module graph (text scan of `crate::` paths, not the compiler) finds these 21 edges.
With all of them gone the largest cycle is 10,759 lines.

| Edge | What is used today | Proposed move |
|---|---|---|
| host → update | `UpdateHost`, `UpdatePolicy`, `LicenseAuthority`, `TauriUpdate*` | move the update wiring out of `host` into the updater crate |
| host → windows | `reveal` | the builder passes a reveal callback |
| host → devtools | `glob_match` | move `glob_match` to a leaf module |
| host → crash_commands | `CrashSink` | move the trait below `host` |
| host → caller_gate | `CallerFacts`, `Denial`, `gather` | split the pure caller types from gathering |
| host → app_lock, engine → app_lock | `EngineLockError` | move the error to a leaf module |
| engine → STATE | `EVENT_ENGINE` | move event names to a leaf `events` module |
| watchdog → STATE | `EVENT_STALL` | same |
| menu → STATE | `ShellState` | take the menu maps as arguments |
| consent → STATE | `winapi` | give the `windows` re-export its own leaf module |
| lifecycle → overlay_host, surface, content_webview | managed state and `close_hides`, `forget` | lifecycle defines hook traits; the three register them |
| window_state → lifecycle | `may_change_state`, `reveal_mode`, `RevealMode`, `RevealSource` | move the reveal policy to a leaf module |
| windows → main_reveal | `MainReveal` | move the type below `windows` |
| startup_extension → lifecycle | `set_owner_reveal` | move owner-reveal state to the reveal policy module |
| notify → lifecycle | `qa_background` | same |
| devtools → webview2_menu | `InspectRule` | move the rule type into `devtools` |
| open_paths → commands | `guard_command`, `require` | move the two guards to a leaf module |

## Public paths

Every type keeps its `rightkit_tauri_shell::…` path through `pub use`, so the moves alone change no app.
Three changes can reach apps and need checking against the compiler:

- `ShellState` fields that are `pub(crate)` must become visible to the crate that reads them.
- A moved type that has inherent methods or trait impls elsewhere must take them with it (orphan rule).
- `$crate::` paths inside `handler!` must still resolve.

## Apps that use the affected modules

Counted 30 December 2026 from each app's local checkout; grouped `use {…}` imports are not counted, so these are floors.

| App | Modules of the cycle it names |
|---|---|
| heardright | host, update, startup_extension, crash_commands, lifecycle, windows, tray, idle, commands |
| coderight | host, update, commands, crash_commands, windows, window_state, notify, main_reveal |
| viewright | host, preview, devtools, startup_extension, open_paths, webview2_menu, menu, windows, update, `ShellState`, frameless |
| cutright | host, commands, windows, `ShellState`, engine, devtools, crash_commands |
| prana | lifecycle, host, startup_extension, idle, crash_commands |
| genright | `ShellState`, host, engine |
| ward | host, startup_extension, engine |
| postright | host, engine |

## Order

1. Leaf moves (events, `winapi`, errors, `glob_match`, guards, reveal policy). Small and mechanical.
2. Lifecycle hook traits and the `menu` and `host` inversions.
3. Assign the resulting layers to crates, none over 19,500 lines. Four new crates may not be enough:
   the shell has about 69,700 lines, so at least four crates including the shell are needed with no slack.

Each step compiles on its own in the Linux loop (`docs/CI.md`, "The compile loop").
