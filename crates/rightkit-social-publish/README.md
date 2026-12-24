# rightkit-social-publish

Social platform publish adapters (X, Bluesky, Mastodon, Threads, Instagram, Facebook, LinkedIn, Pinterest, TikTok, YouTube) with a no-retry HTTP layer, Retry-After parsing, media checks, pinned API versions and error-text redaction.

Moved into RightKit from PostRight (postright-engine publish adapters, http, media, platform, api_versions; postright-protocol publish payload) on 2026-11-01.

## Publish queue

`queue::enqueue`, `get`, `list` and `cancel`, and `drive::run`, work over ports the host implements: `queue::PublishQueueStore` (job inserts and lists), `queue::CalendarReader` (the approved entry, `first_comment` included) and `queue::PublishGate` (the text gate and the claim check, both required). `enqueue` writes a job only when both checks answer `Pass` for the post: a refusal, an unknown answer or an error writes nothing. The gate judges `PostToGate::texts`, which holds the caption, the follow-up comment and the text in the settings. The host passes its job-id and idempotency-key prefixes in `queue::JobNames`.
