# Changelog

## 0.1.1

- Fix: `Library::save_progress` runs the prior-progress read, `watched` upsert, and `progress` upsert inside one immediate SQLite write transaction so a failed progress write rolls back `watched` and retries never double-count a play.
- Fix: `Library::set_watched` rejects non-array `videoIds` and non-string or empty array entries with `invalid_input` before opening a transaction, leaving `watched` and `progress` untouched.

## 0.1.0 (unpublished)

- Moved from an app, written, not compiled. The database schema (version 1) and every stored value are unchanged.
  - `Library::open` takes a `Config` (TMDB key account, user agent, `Limits`) in place of a user agent; the crate's limit constants are gone.
  - A URL with a password and no username is refused.
  - Adding a watchlist title again without a poster keeps the stored poster.
- A watched list: `set_watched`, `watched`, `Limits::watched_page`, `Limits::marked_videos`. Reaching the end counts once. Schema version 2 adds its table and fills it from progress saved at 95% or more; that one-time fill uses 95% whatever `Limits::finished` is. Not compiled.
