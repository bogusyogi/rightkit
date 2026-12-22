# Changelog

## 0.1.0

- A scheduled send that failed, offline included, is retried by the sync loop once its time has passed; only the quit drain retried it.
- First release: the UI-free engine of a desktop mail app behind a host-supplied configuration.
- A send that never reached Gmail uses up none of its attempts, given-up sends take no place in the retry sweep or
  the quit drain, and `drafts.outbox_send_again` sends a given-up one again.
