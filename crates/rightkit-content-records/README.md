# rightkit-content-records

Content records: reusable media keyed by venture, channel and account, with stable occurrence ids, per-platform cooldowns, expiry, withdrawal, caption and CTA variants, and experiment verdicts.

The rules are store-free. The host implements `ContentStore` (a `WriteTxn` plus the record, variant, occurrence, metric and observation reads and writes) over its own tables and migrations. `may_publish` is the question the publish path asks before it posts a calendar entry that a content occurrence names.

Moved into RightKit from PostRight (engine `content.rs` and protocol `content.rs`) on 2026-12-24.
