# Changelog

## 0.1.0

- New. The channel store's migration list (steps 1 to 44, SQL unchanged) and open path, and backup and restore of the store, moved from PostRight's engine. File names, format strings, engine version and the publish job table step are supplied by the application.
- `analytics`: the SQL of the four `rightkit-social-analytics` stores (metric import, optimise proposals, insight pulls and observations, tracked links and visits), moved from PostRight's `analytics_store.rs` with the SQL unchanged.
