# Changelog

## 0.3.2

- **Fixed:** `link.get` refuses a `link_id` that is not a `lnk_` id from `link.create` with `bad_input`, not `not_found`. Not compiled.
- **Fixed:** the `analytics.pull` input prints `<redacted>` for its token in `Debug` output. Not compiled.
- **Fixed:** TikTok comments, likes, shares and views are `unverified` in the registry, not `available`, because their lag was never verified. Not compiled.
- **Fixed:** a visit's `source_note` longer than 1024 bytes is refused. Not compiled.
- **Fixed:** listing observations reads each job's lineage once, and a metric import matches its rows through an index. Not compiled.

- Requires `rightkit-social-publish` 0.3.0.
- A publish record that cannot be read is recorded as a skipped job in the analytics pull instead of failing the whole pull. Not compiled.

## 0.3.1

- Publish the dependency requirements main already declares: `rightkit-fs` 0.5.0, where the published 0.3.0 requires 0.4.8. The 0.3.0 manifest on crates.io stays as published; this version carries the new requirements.

## 0.3.0

- Breaking for dependents: dependency requirements `rightkit-social-publish` 0.1 -> 0.2. 0.2.0 was published before these requirements were raised; a semver-breaking dependency is a breaking change, so they ship as 0.3.0 instead of changing 0.2.0 in place (#1572). No source change in this crate since 0.2.0.

## 0.2.0 (unpublished)

Taken on the recommended option of the shape review (`docs/audits/2026-11-11-shape-matrix/reports/cut-post-redraw.md`), pending the owner's confirmation.

- Breaking: the `engine-commands` feature and its `cmd::retention` module (CutRight's retention-to-timeline-cuts commands `retention.import`, `retention.list`, `retention.proposals`, `retention.apply`) are gone. They are video editing and moved, unchanged, to `rightkit_autoedit::cmd::retention` (`rightkit-autoedit` 0.2.0, feature `engine-commands`). The crate no longer depends on `rightkit-engine-host`, `rightkit-video-project`, `rightkit-timeline`, `rightkit-transcript` or `rightkit-autoedit`.
- README and description name everything the crate holds.

## 0.1.2 (unpublished)

- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.

## 0.1.1 (unreleased)

- Added `analytics`: `analytics.pull` (and `pull_with`), `list`, `latest`, `summary`, `lineage_put`, `registry`, `gate` and the metric registry over a host-implemented `AnalyticsStore`, whose `http_get` is the HTTP seam. Additive.
- Added `protocol` (analytics, metric-import and optimise payload shapes) `metric_import` over a host-implemented `MetricImportStore` and `optimise` over an `OptimiseStore`. Additive.
- Added `links::LinksStore` and the campaign and link commands (`campaign.put`, `campaign.list`, `link.create`, `link.get`, `link.list`, `link.record_visit`, `link.attribution`); `UtmPolicy::validate`; link payload shapes in `protocol`. Additive.

## 0.1.0 (unreleased)

- First RightKit release, moved from PostRight (postright-engine links.rs pure link rules; postright-protocol UtmPolicy).
