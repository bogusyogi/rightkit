# rightkit-text-gate

The deterministic gate a text passes before it is published: `rightkit-review` text rules plus claim citation and unannotated-number rules, under a versioned per-scope policy, with stored verdict records.

A publisher calls `require_pass(conn, host, names, scope, subject_id, text, claims)`. It returns a `GatePass` or a `Refusal`; hold, block and every error refuse.

The host implements `GateHost` (its channel and proof tables), adds `SCHEMA` to its migrations and supplies its rule ids in `GateNames`.

Limits: the text is not NFC-normalised (supply NFC); `one`, articles and ordinals are not number words; retired claim text is not searched for.

Moved into RightKit from PostRight (postright-engine gate.rs).
