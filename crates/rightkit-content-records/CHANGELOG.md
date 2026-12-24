# Changelog

## 0.1.0

- New crate. Moved from PostRight's engine `content.rs` and protocol `content.rs`: `content.put`, `get`, `list`, `withdraw`, `add_variant`, `plan_occurrence`, `cancel_occurrence`, `mark_published`, `next_allowed`, `experiment_summary` and `declare_metric`, routed by `dispatch`.
- `may_publish`: the publish path's check that a calendar entry's content record is not withdrawn or expired, and its occurrence not cancelled.
- The 24-hour observation rule is a pure function here (`rules::compared_value`). It repeats the private rule in `rightkit-content-plan` `hook_test`; that copy should import this one once it is exported.
- Storage is the host's, through `store::ContentStore`. The schema (`content_records`, `content_variants`, `content_occurrences`, `content_primary_metrics`) and its migrations stay with the host.
- Uses `rightkit-social-publish` for `Scope`, `PLATFORMS`, instants, `Fail` and the transaction and channel helpers.
