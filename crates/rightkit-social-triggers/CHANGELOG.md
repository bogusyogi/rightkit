# Changelog

## 0.1.0 (unreleased)

- New crate. `trigger.*` rules, proposals, approval pacing and outcome recording, moved from PostRight's engine triggers module, over host-implemented `TriggerStore` (tables and a write transaction, via `WriteTxn`), `TextGate` and `PrivateReplyLedger` traits.
- Fixed: `trigger.evaluate` applies the keyword before its limit. The scan pages through open comments until `limit` matching comments are proposed; non-matching comments no longer use up the limit.
- Fixed: approving a `dm` proposal re-checks, at approval, that the sender has not opted out and that no private reply to the comment is sent, in flight or of unknown state. A failed re-check is `dm_blocked`; the proposal stays pending.
- Stored ids, error codes and event words are unchanged. The default approvals per hour stays 20 (the DM default is 60; not reconciled here).
- Requires `rightkit-social-inbox` 0.4.0. Not compiled.
