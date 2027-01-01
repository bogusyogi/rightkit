# Changelog

## 0.2.1

- Depends on `@rightkit/agent-ui-core` 0.3. No other change.

## 0.2.0 (unpublished)
- Fixed: `usePersistentTerminal` let each call cancel the others, so a process poll could drop a send, a launch or the loading state. Only the process list is latest-wins now; polling pauses while hidden and the log is polled too. Not compiled.
- **Breaking:** the `TerminalPane` and `PersistentTerminal` views and the `TerminalSlot` component are removed (`components/TerminalPane`, `components/PersistentTerminal`); the host draws them from the hooks. `hooks/useTerminalPaneLayout` exports `TerminalPaneProps`. Not compiled.
- `useTerminalPaneLayout` takes `onSendInput` and `onStopProcess` and returns `handleInputKeyDown`, `confirmStop` and `separatorValues`; `useTerminalOverlay` returns `confirmStop` and `busy`, and its `terminal` now needs `stopProcess`. Not compiled.

- Added `terminalOutputText`; `terminalControls` also returns `hasSubmittableInput`. Not compiled.
- The output pane follows new output and a newly chosen process, and stays where it is after scrolling up; it used to scroll only once, before any output existed. Not compiled.
- New `terminalControls`: what a terminal surface may do now, read from the pending action. `useTerminalPaneLayout` and `useTerminalOverlay` return its flags.
- Changed: `useTerminalOverlay` also owns the selected process, the stop candidate and the input keys, and returns at most five suggestions. It needs `hasSession` and the full persistent terminal state.
- New `selectTerminalProcess`.
- **Breaking:** requires `@rightkit/agent-ui-core` 0.2; its types are in the public API.
- New: `useTerminalOverlay` (keep-alive overlay, suggestions, ghost text) and `useTerminalPaneLayout` (resizable process list; storage key passed in). The package components use them.
- New `components/terminalSlot`: `useTerminalSlotRef` and `useTerminalSlot` let a host place the persistent terminal in a slot it draws itself.

## 0.1.0

- First release. Persistent terminal pane and its React hook.
