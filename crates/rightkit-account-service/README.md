# rightkit-account-service

The level-1 account service of a user-owned vault: who you are, and where your vault is. It never sees a master password, a key or vault data.

## Routes (`/api/account/v1`)

All are `POST` with a JSON body. Shop sign-in is below. Errors are `{"error":{"code","message"}}`; `429` carries `Retry-After`.

| Route | Body | Returns |
|---|---|---|
| `/signup/email` | `{email, account_pw_verifier, totp_seed?}` | `{account_id}` |
| `/login/email` | `{email, account_pw_verifier, totp_code?}` | `{account_id, sync_worker_url?, access_ticket, ticket_expires_at, level1_session, session_expires_at}` |
| `/login/oauth` | `{provider: "google"\|"apple", id_token, nonce?}` | as `/login/email` |
| `/login/bind` | `{level1_session}` or `{recovery_session}`, with `{email, account_pw_verifier, totp_seed?}` or `{provider, id_token, nonce?}` | as `/login/email` |
| `/session/app` | the cookie, and `{redirect_uri, code_challenge, state}` from the address of the page an app opened | `{return_to}`: where to send the browser. Only after the person pressed a button that names the app: anybody can make a link to that page. A redirect that is not the app's own is refused |
| `/login/app` | `{code, code_verifier, redirect_uri}` | as `/login/email`. The code works once, for a minute, for the app that began |
| `/login/again` | `{level1_session}` | as `/login/email`, without a new session. Another access ticket while the session is current; it is neither spent nor renewed, and the ticket ends with it |
| `/cf/provision` | `{level1_session, oauth_code, code_verifier, redirect_uri, worker_bundle_hashes, owner_claim, public_key, salt, kdf}` | `{sync_worker_url, cloudflare_account_name?}` |
| `/cf/cleanup` | `{level1_session}` or `{cleanup_token}` | `{removed}`. Tries again to revoke a permission that was not; see below |
| `/recover/cf-prove` | `{oauth_code, code_verifier, redirect_uri, account_id?}` | `{account_id, recovery_session, session_expires_at, sync_worker_url?, recovery_ticket?, access_ticket?, ticket_expires_at?, email_masked?}` |

A `502 revoke_failed` that carries `cleanup_expires_at` (unix seconds) means the service still holds the permission and `/cf/cleanup` can try again until then. Without it, the person removes the permission in the Cloudflare dashboard. After `/cf/provision` the answer also has `sync_worker_url` and `cloudflare_account_name?` when the vault was set up, or `setup_error` (a code) when it was not. There `/cf/cleanup` takes any current `level1_session` of the same account, spent or not. After `/recover/cf-prove`, where nobody is signed in, the answer has a `cleanup_token` to send instead. `removed: false` means only that nothing is held now: it is also the answer after the time has passed or the service was restarted, and the permission may still be there. Only the native server holds permissions.

`409 choose_account` carries `vaults: [{id, created_at?, email_masked?}]`; send one `id` as `account_id` with a new Cloudflare code. `created_at` (unix seconds) is kept for vaults set up from 0.9.0 on; `email_masked` only for an email sign-in.

`/login/bind` **replaces** the account's login and authenticator; the old ones stop working, and every `level1_session` issued before the change is refused. It is also how a forgotten account password is reset.

### Shop sign-in

This service shares its host with a SellRight store (`/v1/*` is the store, `/api/account/v1/*` this service), where people sign in; sign-up, passwords, Google, Apple, passkeys and mail are the store's. The browser's `sr_cust` cookie reaches both.

| Route | Body | Returns |
|---|---|---|
| `POST /session` | `{}` | as `/login/email`, and the `email` signed in, to show the person |
| `POST /login/bind` | `{recovery_session}` alone | as `/login/email`; the vault account now belongs to the signed-in customer |

The app may share the store's host, as Ward and Prana do, or have one of its own on the same registrable domain, or the browser does not send the cookie. On a shared host every page can read what is typed in the app, so no page of it may run an outside script. Both routes need `Origin` equal to `WEB_ORIGIN`, the app's; a missing one is refused. Any other route refuses a wrong `Origin` and takes a missing one, as the native apps send none. Answers carry CORS headers for that one origin. `IDENTITY_COOKIE` can name `__Host-sr_cust`, which no other host of the domain can plant. The service sends the store only the `sr_cust` cookie, to `GET /v1/shop/auth/me`, with `x-store-slug` and `x-forwarded-host` taken from its own settings, never from the caller. The account is `sellright:<app>:<customer id>`, never the address, and not the store's slug, so a renamed store keeps its accounts. A SellRight customer id is a random UUID, the same in no two stores and never given again, so it names one person; an id of any other form is refused as an outage. A copy of the store's database holds the same ids and sessions: `IDENTITY_ORIGIN` must be the live store's, never a restored or staging copy's. A customer whose address is unconfirmed is refused. A store that does not answer is `502`, not signed out.

A lost sign-in is reset at the store. Moving a vault to another customer takes the Cloudflare proof; a shop session alone cannot, and `/login/bind` with its `level1_session` is refused for a shop account.

Settings: `APP_PROFILE` (`ward` or `prana`, required), `IDENTITY_ORIGIN`, `IDENTITY_STORE`, `IDENTITY_STORE_HOST`, `WEB_ORIGIN`. Without all three `IDENTITY_` settings the routes above answer `501 provider_not_available`. Codes: `signed_out`, `origin_refused`, `email_unverified`, `recovery_required`.

### Limits

A network is an IPv4 address or an IPv6 /64. A successful request counts like any other and clears nothing. There is no limit on an account alone.

| Counted | Allowed a minute | Block |
|---|---|---|
| one network and one address, on `/login/email` and on `/login/bind` with an email | 5 | 60 s, doubling to an hour |
| one network, all sign-in routes together (`/login/*`, `/session`, `/cf/provision`, `/cf/cleanup`, `/recover/cf-prove`) | 60 | 60 s |
| one network, `/signup/email` | 20 | 60 s |
| one IPv6 /48, sign-in routes and sign-up counted apart | 300 | 60 s |

The limits apply in that order, and a request one of them refuses is not counted by those after it. A network already
blocked is refused before anything is written for the login it names.

## The verifier

`client::account_pw_verifier(email, password)` is the only implementation. A client depends on the `rightkit-account-client` crate (re-exported here as `client` behind the `client` feature) and calls:

- `client::sign_up(&transport, email, password)` → `account_id`
- `client::sign_in(&transport, email, password, totp_code)` → `SignedIn {account_id, sync_worker_url, access_ticket, ticket_expires_at}`

`Transport` is one blocking `post`. An asynchronous caller uses `sign_up_request`/`read_sign_up` and `sign_in_request`/`read_sign_in`. `ClientError::code()` is stable.

Encodings:

- Bytes are lower-case hex: `account_pw_verifier`, `public_key` (32 bytes) and `salt` (16). `kdf` is `{memory_kib, iterations, lanes}`.
- `totp_seed`: base32, 16 to 64 bytes. Codes are SHA-1, 6 digits, 30 s.
- `ticket_expires_at`: unix seconds. Tickets live 10 minutes and are used once.
- `owner_claim`: `{entry}`, the root self-enrolment; its `account` is the `account_id`. The service posts it with `{public_key, salt, kdf}` to the new Worker's `/v2/owner/claim`.
- `worker_bundle_hashes`: module path to SHA-256 hex.
- `account_id` on `/recover/cf-prove` is needed only when the Cloudflare account holds several vaults.

Error codes a client acts on: `account_exists`, `login_refused`, `totp_required`, `ticket_refused`, `vault_exists`, `vault_taken`, `bundle_mismatch`, `setup_failed`, `revoke_failed`, `not_proven`, `choose_account`, `provider_not_available`.

## What is stored

`{account_id, login_identity, sync_worker_url}` per person, plus for the email route a salted HMAC of the verifier and the authenticator seed, and when a vault was set up. A permission awaiting `/cf/cleanup` is in memory only. Besides that, only expiring rows: used ticket ids, used codes and attempt counters (keys are digests).

## Hosts

The Worker host (`wrangler.toml`) uses D1, `fetch`, and an R2 bucket bound as `BUNDLE` holding the `dist` of `@rightkit/cloudflare-workers`, version 0.2.0 or newer, as published: `manifest.json` and the folders beside it. It installs `vault-sync`; the package's other Workers may stay, and are not used.

Only a member with the role `Super Administrator - All Privileges` in a Cloudflare account (read from `/memberships`), its owner here, sets a vault up in it or proves it: another member is refused with `not_the_owner` before anything is written, or with `not_proven`. A consent for several such accounts is refused with `choose_cloudflare_account`. The service keeps the id of the Cloudflare account with the vault's address, and takes a proof only from that account.

The set-up is `rightkit-cloudflare-setup`'s, driven by its `apply_over` through the host's outbound calls.

## Not yet proven on a real Cloudflare account

The OAuth scope names, the revoke endpoint, Worker-to-Worker claim over `workers.dev`, and Cloudflare as a level-1 sign-in (not offered).

## On a server

`cargo build --release -p rightkit-account-service --no-default-features --features server` gives one program with SQLite built in. It listens on this machine only, behind the site's web server, which sends it `/api/account/` and nothing else. One program serves one app: Ward and Prana each run their own, with their own `DATA_DIR`.

| Setting | |
|---|---|
| `APP_PROFILE` | `ward` or `prana` |
| `LISTEN` | default `127.0.0.1:8790`. Use a private address when the web server runs in a container; never a public one |
| `DATA_DIR` | the accounts, `ticket.key` and which app they are for; made private to the user. See Backup |
| `BUNDLE_DIR` | the `dist` folder of `@rightkit/cloudflare-workers`, as for `BUNDLE` above |
| `CLIENT_IP_HEADER` | required: the header the web server sets to the caller's address. A request without exactly one address in it is refused; the request limits rest on it |
| `WEB_ORIGIN`, `CF_CLIENT_ID`, `CF_REDIRECT_URIS`, `GOOGLE_CLIENT_IDS`, `APPLE_CLIENT_IDS`, `IDENTITY_ORIGIN`, `IDENTITY_STORE`, `IDENTITY_STORE_HOST`, `IDENTITY_COOKIE` | as for the Worker host |

`SITE_SIGN_IN_ONLY=yes` closes the routes for an address and password or a provider, for an app whose people sign in at its site.

No setting is a secret. `GET /healthz` answers `{"ok":true}`; do not publish it. The program logs no request, address, cookie or token.

**The web server.** Only it may reach `LISTEN`: whoever else can may choose the address the limits count, so close the port to every other program and network. Pass the path on unchanged. Behind Cloudflare the caller's address is in `CF-Connecting-IP`, and is true only from Cloudflare's own addresses; nginx's `$remote_addr` would be Cloudflare's, and strangers would share one limit.

```nginx
# http:
limit_conn_zone $binary_remote_addr zone=account:1m;

# server, with `set_real_ip_from` for each of Cloudflare's ranges:
real_ip_header CF-Connecting-IP;
client_header_timeout 10s;

location /api/account/ {
    # LISTEN. With nginx in a container: the host's address on that container's network, not 127.0.0.1.
    proxy_pass http://127.0.0.1:8790;
    proxy_set_header X-Real-IP $remote_addr;   # CLIENT_IP_HEADER=X-Real-IP
    client_max_body_size 40k;
    client_body_timeout 10s;
    proxy_read_timeout 300s;
    limit_conn account 20;
}
```

The program has no limit on idle connections of its own; the web server's stand in for it.

**The user and the service.** Run it as a user of its own without a login, which owns `DATA_DIR` and nothing else. `DATA_DIR` needs a file system with hard links, as Linux's own are. Restart it when it ends. Give it five minutes to stop (`TimeoutStopSec=300`): a set-up under way finishes and gives its Cloudflare permission back, even when its caller has left. Killed before that, the permission stays until the person removes it in the Cloudflare dashboard.

**Backup.** Back up `app` and `ticket.key` once and the accounts often, to a private place. Copying `accounts.sqlite` while the program runs loses the newest accounts; use `sqlite3 accounts.sqlite ".backup copy.sqlite"`, or stop the program first. To restore, stop it, put `app`, `ticket.key` and the copy, named `accounts.sqlite`, back together, owned by the service's user, remove `accounts.sqlite-wal` and `-shm`, and start. Without the right key every vault has to be upgraded before it takes a ticket again, so the program does not start when the key is missing beside accounts.
