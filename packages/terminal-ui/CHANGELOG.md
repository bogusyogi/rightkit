# Changelog

## 0.2.0 (unpublished)

- New `selectTerminalProcess`.
- **Breaking:** requires `@rightkit/agent-ui-core` 0.2; its types are in the public API.
- New: `useTerminalOverlay` (keep-alive overlay, suggestions, ghost text) and `useTerminalPaneLayout` (resizable process list; storage key passed in). The package components use them.
- New `components/terminalSlot`: `useTerminalSlotRef` and `useTerminalSlot` let a host place the persistent terminal in a slot it draws itself.

## 0.1.0

- First release. Persistent terminal pane and its React hook.
