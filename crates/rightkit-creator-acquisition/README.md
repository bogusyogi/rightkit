# rightkit-creator-acquisition

Store-free creator acquisition rules: an approved catalogue run, counter provenance, media retention and the reference-media refusal, grounded labels, correlation, playbook medians and the staged run model.

The crate holds the rules and the wire shapes. Storage is a port: the host implements `AcquisitionStore` and `AcqTxn` over its own database, and keeps its own schema and migrations. No SQL lives here.

Moved into RightKit from PostRight (`crates/engine/src/acquisition.rs` and `crates/protocol/src/acquisition.rs`, schema v38 and v41 rules) in the PostRight move, wave 1, piece 9.

## Entry points

- `dispatch(store, store_root, engine, method, input)` routes the `acquisition.*` methods listed in `METHODS`.
- `refuse_reference_media(store, scope, media, target)` is the one check that publish and calendar paths call before they offer a media item. It returns `media_not_licensed` for any stored reference record and `Ok` for media the acquisition store does not hold.
- `MediaRef::Id` or `MediaRef::Blake3` names the media; ids are stored and never recomputed by the caller.

## Stored ids

`req.catalogue.<16 hex>`, `appr.<16 hex>`, `media.<16 hex>`, `tr.<media id>.<engine>.<version>`, `pb.<16 hex>` and the stage ids keep the PostRight derivation byte for byte: the first 16 hex digits of the BLAKE3 digest of a canonical JSON text, with sorted keys (`ids.rs`).

## Transcript timing

Word timing in seconds is checked by `rightkit_transcript::check_seconds_timing`. The millisecond transcript contract in `rightkit-transcript` is unchanged.

## Out of scope here

- Scheduling prune: the host decides who calls `acquisition.prune` and when.
- Enforcing the reference-media refusal inside publish or calendar: those paths call `refuse_reference_media`.
- Erase of creator data: the account erase list stays with the store owner.
