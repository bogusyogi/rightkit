# rightkit-cloudflare-setup

Shared Cloudflare Workers setup client for Right Suite apps.

Calls `api.cloudflare.com` directly over `rightkit-http` and signs users in with `rightkit-oauth` (`OAuthConfig::cloudflare`, loopback PKCE S256, OS credential store, default browser only) — no setup relay, no `wrangler`, and no Node on the user's computer.

## What it does

- **Multi-Worker plans (`SetupPlan`):** provisions one or more prebuilt Workers with SHA-256 verified files, D1 databases (and optional idempotent SQL migrations), R2 buckets, Durable Object namespaces and versioned migrations, plain-text vars, secrets, cron schedules, and `workers.dev` routing.
- **In-place var updates (`set_worker_vars`):** sets or changes plain-text vars on a managed Worker via `PATCH /workers/scripts/{name}/settings` without re-uploading code bundles or disturbing secrets.
- **Ownership tagging:** tags every Worker it creates (`tags` + `RIGHTKIT_SETUP_OWNER` binding) and refuses to modify any existing untagged Worker (even if its `workers.dev` address is off). Pre-existing D1 databases and R2 buckets without proof of ownership (not bound to a tagged Worker) are refused rather than taken over.
- **Realtime TURN keys:** preserves existing `TURN_KEY_ID` + `TURN_KEY_API_TOKEN` secrets on re-runs; when missing, creates a TURN key, writes both secrets straight to the Worker without logging, verifies live ICE credential generation, and only then deletes an older TURN key created by this crate.
- **Free-plan safe:** refuses paid-only Durable Object `new_classes` migrations unless opted in and maps Cloudflare paid-plan / upgrade errors to `SetupError::PaidPlanRequired`.
- **Single home for Cloudflare setup:** supersedes `crates/rightkit-vault-sync-worker/scripts/cf-deploy.mjs`; `packages/vault-web`'s TypeScript setup client will move onto this crate in a follow-up PR.
