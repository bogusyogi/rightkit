# Changelog

## 0.1.0

- Fixed, not compiled: restoring an older backup brought back approvals for entries posted since, so they posted again. A restore now marks every approval `invalidated`; a person approves again what is still to go out.
- New. The channel store's migration list (steps 1 to 44, SQL unchanged) and open path, and backup and restore of the store, moved from PostRight's engine. File names, format strings, engine version and the publish job table step are supplied by the application.
