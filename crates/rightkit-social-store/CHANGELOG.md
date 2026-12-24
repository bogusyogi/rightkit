# Changelog

## 0.1.0

- New. The channel store's migration list (steps 1 to 44, SQL unchanged) and open path, and backup and restore of the store, moved from PostRight's engine. File names, format strings, engine version and the publish job table step are supplied by the application.
- `Tables`: SQL adapters for the port traits of `rightkit-content-records`, `rightkit-social-triggers` (with the read-only private-reply ledger) and `rightkit-research-digest`, over the handle's `StoreSql`.
