# Changelog

## 0.2.1

- `conduit` moved here from `rightkit-agent-engine-core`, which re-exports it.

## 0.2.0

- Breaking: `tool_loop_idempotency` is removed; `loop_tree` in `rightkit-agent-engine-core` replaces it.
- The repeat detector judges late reads by shape and result, and forgets the repeats of a shape when the workspace changed between them.
- Carried from CodeRight's harness comparison.
## 0.1.0

- First release: split out of `rightkit-agent-engine-core` 0.4.0.
