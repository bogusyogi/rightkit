# Changelog

## 0.1.0

- `drafts.send_email` refused by the app lock before the outbox row exists says so in its own words, apart from a lock that lands later.
- Remote images load by default only for a profile that saved that choice.
- A scheduled send that failed, offline included, is retried by the sync loop once its time has passed; only the quit drain retried it.
- Each background sync writes one timing line to the performance log: duration, peak parallel fetches, rate-limit replies and waits.
- First release: the UI-free engine of a desktop mail app behind a host-supplied configuration.
- `data_move`: `remove_stopped_copy`, `leftovers` (backups included) and `old_left_notice` for the shell; a side file in a new folder with no database is refused unless the move records it.
- A send that never reached Gmail uses up none of its attempts, given-up sends take no place in the retry sweep or
  the quit drain, and `drafts.outbox_send_again` sends a given-up one again.
