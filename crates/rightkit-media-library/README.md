# rightkit-media-library

A media library on SQLite: opened-history, watchlist, playback progress ("continue watching") and a unified search that merges catalogue results by id and adds TMDB watch providers when the user has set a TMDB key.

- `Library::open(path, credentials, config)`. The app passes the database path, the credential store (`None` disables TMDB) and a `Config`: key account, user agent and every limit.
- `record_history` accepts https URLs without a fragment or user info. It cannot know which query parameters are safe, so the caller strips the URL first.
- Availability from TMDB is indicative, never proof of entitlement.
- Watched marks and play counts are kept separately from progress (`set_watched`, `watched`).
