# Changelog

## 0.1.0

- New. The channel and proof commands (`channels`), the contract commands (`contracts`) and the account erase
  (`erase_rows`), moved from PostRight's engine. It deletes what PostRight deleted; every other scoped table
  is named in `ERASE_KEPT` with its reason, and a test holds a new table to that.
- New. The channel store's migration list (steps 1 to 44, SQL unchanged) and open path, and backup and restore of the store, moved from PostRight's engine. File names, format strings, engine version and the publish job table step are supplied by the application.
