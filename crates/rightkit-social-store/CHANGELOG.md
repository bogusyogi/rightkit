# Changelog

## 0.1.0

- New. The channel and proof commands (`channels`), the contract commands (`contracts`) and the account erase
  (`erase_rows`), moved from PostRight's engine. The erase now also covers the whole-scope tables it missed
  (content library, hook tests, research, gate records and policies, trigger pacing, review device grants and
  creator acquisition); they go with the scope's last account.
- New. The channel store's migration list (steps 1 to 44, SQL unchanged) and open path, and backup and restore of the store, moved from PostRight's engine. File names, format strings, engine version and the publish job table step are supplied by the application.
