# Changelog

## 0.1.0 (unpublished)

- Moved from an app, written, not compiled. The database schema (version 1) and every stored value are unchanged.
  - `Library::open` takes a `Config` (TMDB key account, user agent, `Limits`) in place of a user agent; the crate's limit constants are gone.
  - A URL with a password and no username is refused.
  - Adding a watchlist title again without a poster keeps the stored poster.
- A watched list: `set_watched`, `watched`, `Limits::watched_page`, `Limits::marked_videos`. Reaching the end counts once. Schema version 2 adds its table and fills it from progress saved at 95% or more; that one-time fill uses 95% whatever `Limits::finished` is. Not compiled.
