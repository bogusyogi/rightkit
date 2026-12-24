# Changelog

## 0.1.0 (unpublished)

- Moved from an app, written, not compiled. The database schema (version 1) and every stored value are unchanged.
  - `Library::open` takes a `Config` (TMDB key account, user agent, `Limits`) in place of a user agent; the crate's limit constants are gone.
  - Continue watching skips finished progress before keeping one row per title, so a finished episode no longer hides an unfinished one.
  - A URL with a password and no username is refused.
  - Adding a watchlist title again without a poster keeps the stored poster.
