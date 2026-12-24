# rightkit-text-gate

The deterministic gate a text passes before it is published: `rightkit-review` text rules plus claim citation and unannotated-number rules, under a versioned per-scope policy, with stored verdict records.

A publisher calls `require_pass(conn, host, names, scope, subject_id, text, claims)`. It returns a `GatePass` or a `Refusal`; hold, block and every error refuse.

The host implements `GateHost` (its channel and proof tables), adds `SCHEMA` to its migrations and supplies its rule ids and percent units in `GateNames`.

Before any rule runs, a text holding a hidden character (default-ignorable code points; U+FE0F only after an emoji) or a styled letter or digit (bold, fullwidth, circled and the like) is refused as `text_invalid`.

Limits: the text is not NFC-normalised (supply NFC); `one`, articles and ordinals are not number words; retired claim text is not searched for; look-alike letters of other scripts (Cyrillic, Greek) and superscript or small-capital letters are not folded.

Moved into RightKit from PostRight (postright-engine gate.rs).
