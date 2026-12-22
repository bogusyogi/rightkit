# rightkit-email-alias registry consumer

Standalone consumer, outside the workspace, pinning `rightkit-email-alias` exactly. It runs `src/main.rs`, which exits non-zero on the first failed assertion.

It proves, offline and with made-up values: an alias is created and removed through the host's transport at the provider's one host; a reply without an address is an unconfirmed create; a bad site name and an id of another provider send nothing; a redirect is refused.

It makes no network call and uses no account.
