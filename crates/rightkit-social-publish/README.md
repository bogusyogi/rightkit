# rightkit-social-publish

Social platform publish adapters (X, Bluesky, Mastodon, Threads, Instagram, Facebook, LinkedIn, Pinterest, TikTok, YouTube) with a no-retry HTTP layer, Retry-After parsing, media checks, pinned API versions and error-text redaction.

Moved into RightKit from PostRight (postright-engine publish adapters, http, media, platform, api_versions; postright-protocol publish payload) on 2026-11-01.

## Publish queue

`queue::enqueue`, `get`, `list` and `cancel`, and `drive::run`, work over ports the host implements: `queue::PublishQueueStore` (job inserts and lists), `queue::CalendarReader` (the approved entry) and `queue::PublishGate` (the text gate and the claim check, both required). `enqueue` writes a job only when both checks answer `Pass` for the post: a refusal, an unknown answer or an error writes nothing. The gate judges `PostToGate::texts`, which holds the caption, any follow-up comment, the text in the settings and a LinkedIn or YouTube title cut from the caption. `machine::step_once`, `machine::reconcile_once` and `drive::run` take the same `PublishGate`, refuse a host without the publishing role, and ask both checks again before every write; a refusal there returns the error, leaves the job as it was and sends nothing. An entry with a `first_comment` is refused `comment_unsupported` at `enqueue`: no store can yet hold a published job whose comment answer was lost. The host passes its job-id and idempotency-key prefixes in `queue::JobNames`.
