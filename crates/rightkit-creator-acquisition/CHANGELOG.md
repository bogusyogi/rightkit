# Changelog

## 0.1.0 (unpublished)

- New crate, moved from PostRight's acquisition chain (`acquisition.rs`, protocol `acquisition.rs`). Method names, error codes, output fields and derived ids are unchanged.
- Storage moved behind `AcquisitionStore` and `AcqTxn`. The host keeps the SQL and the schema (v38 and v41 rules stay byte for byte in the host store).
- New `refuse_reference_media`: one check for publish and calendar paths, refusing any stored reference media.
- Word timing in seconds uses `rightkit_transcript::check_seconds_timing`.
