# @rightkit/sync-worker

Cloudflare Worker (D1 for records, R2 for large bodies) that implements the server side of `rightkit-sync-http/1`, the HTTP protocol used by the `rightkit-sync` `HttpBackend`, and of `rightkit-sync-v2/1`, the per-account operation log used by `rightkit-vault-sync` (RightPass). One shared worker for all RightKit apps, multi-tenant by `(app, account_id, zone)`, with accounts spread over several D1 databases (shards). HeardRight is the first consumer (design: `heardright/docs/architecture/2026-10-16-non-apple-sync.md`).

Private package today while v1 is being qualified; see [Single-owner user-owned Cloudflare deployment](#single-owner-user-owned-cloudflare-deployment) below for the recorded distribution decision (versioned release bundle + publishable `@rightkit/sync-worker` package — zero Worker source copied into consuming apps).

Status (ruling rightkit#967): the hosted sync service is live and supported. This Worker is deployed for HeardRight, and the `rightkit-sync` `http` feature is its supported client; the earlier "parked" note in `crates/rightkit-sync` is retired. A later self-hosted deployment of the same Worker (for example for RightPass) uses the same protocol.

## What the server knows

Only ciphertext and ordering metadata. The client-side cipher keeps `name`, `type`, `updated_at`, `deleted_at` in clear and puts every other field into one AEAD blob, which is `enc` here (base64 on the wire, a BLOB or R2 object at rest). The worker never parses `enc`, never logs names or bodies, and cannot read transcripts.

For `/v2` it additionally sees the signed envelope of each operation (account, device id, counter, collection and item ids, revision and parent ids, key epoch, ciphertext hash) and the roster (device ids and public keys). It holds no key and never sees plaintext.

## Protocol (rightkit-sync-http/1, as implemented here)

The normative spec is `crates/rightkit-sync/HTTP-PROTOCOL.md`; this README describes the reference implementation of it. Differences from the spec are listed under "Differences from the spec".

All routes except health need `Authorization: Bearer <sync token>`. Errors are `{"error":{"code","message"}}`.

| Route | Purpose |
| --- | --- |
| `GET /v1/sync/health` | Unauthenticated liveness: `{ok, protocol, max_save_records}` |
| `POST /v1/sync/zones/{zone}` | Idempotent prepare: `{zone, created}`. At most 16 zones per account (403 `zone_limit`) |
| `GET /v1/sync/zones/{zone}/changes?since=&limit=` | One page of changes in `seq` order |
| `GET /v1/sync/zones/{zone}/records/{name}` | Point read: `{record}` or `{record: null}` |
| `POST /v1/sync/zones/{zone}/save` | Batch save, up to `max_save_records` (40 on the free plan, 100 on paid; see Limits) |
| `DELETE /v1/sync/account` | Erase everything for the account (header `x-rightkit-confirm: erase-account`) |

Wire record: `{name, type, seq, change_tag, updated_at, deleted_at, enc}`. Names match `[A-Za-z0-9._:@-]{1,128}`, types `[A-Za-z0-9._-]{1,64}`, zones `[A-Za-z0-9._-]{1,64}`.

Changes: `new_token` is the cursor as decimal text (the client stores it as opaque bytes). `more_coming` is true when the page was cut by `limit` (max 200) or by a 4 MiB body budget. `deleted_record_names` is always empty: deletion is tombstones. When the page reaches the end, `new_token` is the zone's last issued seq. `since` absent or `0` replays from the start. A malformed cursor, a cursor beyond the zone's last seq, or a cursor below the compaction floor answers `410 token_expired`. A missing zone answers `404 zone_missing`.

Save body: `{"policy":"overwrite"|"if_server_unchanged","records":[{name,type,updated_at,deleted_at?,enc?,change_tag?}]}`. `change_tag` is the tag the client last saw (the server row version, decimal text). A name may appear once per save (a repeat is an `invalid_record` outcome).
- `overwrite`: write unconditionally. Used for tombstones.
- `if_server_unchanged`: no `change_tag` means the record must not exist; with a tag it must still match. A mismatch is a per-record `conflict` outcome carrying `server_record` (null when the record does not exist). The check is repeated in SQL inside the write batch, so a concurrent writer cannot slip through.

Response `{outcomes:[...]}`, one per input, in order: `{name,status:"ok",change_tag,seq}`, `{name,status:"conflict",server_record}` or `{name,status:"error",code,message}`. Per-record error codes: `invalid_record`, `record_too_large` (1 MiB), `quota_exceeded`, `blob_store_unavailable`, `blob_store_error`. More than `max_save_records` records answers `400 bad_batch` and the message names the limit.

Status mapping for the client (`HTTP-PROTOCOL.md` section 2):

| Status / code | Client treats it as |
| --- | --- |
| 429 with `Retry-After` | `RetryAfter` |
| 401 (`missing_token`, `invalid_token`, `session_expired`, `token_revoked`) | `Unavailable` (re-auth) |
| 403 (`app_not_allowed`, `zone_limit`) | `Unavailable`. Clients map every 403 to `Unavailable`, not `Cancelled`: the engine applies no backoff after `Cancelled`, so a standing refusal would spin |
| 410 `token_expired` | `TokenExpired` |
| 404 `zone_missing` | `ZoneMissing` |
| 5xx without `Retry-After` | `Transient` (502/503/504: `RetryAfter`) |

## Account operation log (rightkit-sync-v2/1)

New routes under `/v2/sync`, for `rightkit-vault-sync` (the RightPass sync client). Nothing under `/v1` changes: v1 zones, records, saves, compaction and their clients work as before, and v2 shares only authentication, admission (erase marker and rate window), sharding, erase and the storage cap. Wire format: the serde JSON of `rightkit-vault-sync` as is (hashes, keys, signatures and ciphertext are lower-case hex; `OpKind` is `put`/`delete`; roster `action` is `Enroll`/`Revoke`; a pairing nonce is an array of 16 numbers).

| Route | Purpose |
| --- | --- |
| `GET /v2/sync/health` | Unauthenticated: `{ok, protocol, max_push_ops, max_op_ciphertext_bytes, max_push_ciphertext_bytes, signature_verify}` |
| `GET /v2/sync/roster?after=&limit=` | `{entries, head_seq, head_hash, more}`: roster entries after `after`, as stored |
| `POST /v2/sync/roster` | `{entry}` -> `{outcome: "appended"\|"already_present", head_seq, head_hash}` |
| `GET /v2/sync/log?after=&limit=&device=` | `{ops:[{server_seq, op}], head_seq, head_link, prev_link, more, floor, account_floor}` |
| `POST /v2/sync/log/push` | `{ops:[{seq, prev, op}]}` -> `{outcomes, head_seq, head_link}` |
| `GET /v2/sync/checkpoints` | `{checkpoints, floors}`: newest accepted checkpoint of each device |
| `POST /v2/sync/checkpoints` | `{checkpoint}` -> `{accepted, counter, floor}` |
| `GET /v2/files` | `{files:[{id, size, uploaded}]}`: the account's sealed attachments |
| `GET /v2/files/{id}` | The sealed bytes |
| `POST /v2/files/{id}` | Stores sealed bytes (`content-length`, `x-rightkit-sha256`), at most 50 MiB and its tags. The same id with other bytes is 409 `file_exists` |
| `POST /v2/files/delete` | `{ids}` -> `{deleted}` |

### Per-account, hash-chained, gap-free log

The log of an account is `v2_log`, one row per operation, keyed `(app, account_id, seq)`. `seq` starts at 1 with no gap; `link = SHA-256(domain, prev_link, seq, envelope_hash)` (`rightkit-vault-sync/chain/1`, the client's `chain_link`), `prev_link` of seq 1 is 32 zero bytes. `envelope_hash` is the op id, which the worker recomputes from the op's signed bytes and compares with the `op_id` sent.

`push` entries carry the position the client wants (`seq`) and the link it believes precedes it (`prev`). An op is appended only if `seq` is head + 1 and `prev` is the stored head link. The rule is checked in memory and again inside the single `INSERT ... SELECT ... WHERE` (next seq, stored head link, device still active), and the primary key on `seq` and the unique key on `op_id` back it, so two racing writers cannot create a gap, a fork or a duplicate. Ops of one push must chain from each other; after the first refusal the rest answer `chain_mismatch`, so a push lands as a prefix. A client that gets `chain_mismatch` pulls, then pushes again with the new head (the position is not signed, so a signed op can be re-pushed).

Outcomes, one per op, in order: `{status:"accepted", server_seq, link}`, `{status:"duplicate", server_seq, link}` or `{status:"rejected", permanent, code, message}`. **Idempotent on `op_id`**: a retry of an op already in the log answers `duplicate` with the original position and link, whatever `seq` and `prev` the retry carries (even if its device has been revoked since). Codes: `invalid_op`, `op_too_large`, `op_id_mismatch`, `account_mismatch`, `bad_signature`, `device_revoked` (all permanent); `device_unknown`, `chain_mismatch`, `quota_exceeded` (retry later).

**Ciphertext only, bounded.** The worker stores the signed metadata and the sealed bytes it was given, and checks that the bytes match the signed `ciphertext_hash`. A put needs 1 to 512 KiB of ciphertext (`MAX_CIPHERTEXT` of the client crate), a tombstone none and at least one parent; a push is at most `max_push_ops` ops (the v1 `max_save_records`: 40 on free, 100 on paid) and 2 MiB of ciphertext (`413 body_too_large` above). Ciphertext counts against `ACCOUNT_STORAGE_CAP_BYTES` together with the v1 records (a running total on each log row; the cap is soft under concurrency). Not parsed or checked: the revision id (the clients recompute it), parents, key epoch and the per-device counter order (clients verify them in log order).

`pull` returns ops after `after` with no gap (at most 200 per page and a 4 MiB wire budget), the head, and `prev_link`, the stored link at the cursor (zeros for 0): the client compares it with its own to see a fork below its cursor. `409 cursor_ahead` answers a cursor beyond the head.

### Device roster (signed, opaque)

`v2_roster` stores each `RosterEntry` JSON whole, in order, keyed `(app, account_id, seq)`; `v2_devices` holds the only data the worker acts on: device id, Ed25519 public signing key, revoked flag (roster seq and time). On `POST /v2/sync/roster` the worker checks, from public data only: contiguous `seq`, `prev_hash` equal to the stored head hash (hash = `rightkit-vault-sync/roster-hash/1`), device id derived from both keys, a first entry that is a self-enrolment, an active signer, no repeat of a device, a revocation of a known active device with the keys it holds and never of the last active one, `log_seq`/`log_link` equal to this account's stored chain, a pairing proof and the new device's countersignature present on an enrolment, and the signatures. A different entry at a stored seq is `409 seq_taken`; an identical one is `already_present`; other refusals are `422` with a code (`seq_gap`, `prev_hash_mismatch`, `device_id_mismatch`, `log_position_mismatch`, `log_position_regressed`, `bad_root`, `signer_unknown`, `signer_revoked`, `device_present`, `key_reuse`, `too_many_devices`, `pairing_required`, `revocation_fields`, `device_unknown`, `already_revoked`, `key_mismatch`, `last_device`, `bad_signature`, `bad_subject_signature`, `account_mismatch`, `roster_full`).

The roster is append-only, so an entry the worker stores and the clients then refuse would sit at its head and stop every device from syncing. The worker therefore also makes the refusals of the client's `Roster::apply` that need only public data: a key of the entry already used (in either role) by an enrolled device (`key_reuse`), more than 32 active devices (`too_many_devices`), a `log_seq` below the previous entry's (`log_position_regressed`), a countersignature on the root entry (`bad_root`) and a pairing proof or countersignature on a revocation (`revocation_fields`).

**Write refusal.** A log op whose device is not in the roster is refused (`device_unknown`, retried by the client once the roster entry exists); one whose device is marked revoked is refused for good (`device_revoked`), in the same statement that appends, so a revocation landing between check and write wins. The worker does not know the revocation's log window: it refuses everything from a revoked device from the moment the revocation is stored. Clients still apply the window of the roster log position themselves.

The worker cannot know who the account's root device is: the first roster entry is accepted from whoever holds the account token. Clients pin the root device (the pairing flow) and verify every entry; the worker's checks make a hostile or buggy writer unable to fork or reorder the roster, not unable to start it.

### Signature checks (Ed25519)

Signatures are verified with WebCrypto `Ed25519` (falling back to `NODE-ED25519`) wherever workerd provides it. `GET /v2/sync/health` reports `signature_verify`. `REQUIRE_ED25519` defaults to on (it is off only when set to `false`, case-insensitive). With it on, a runtime that has neither algorithm refuses every write (`POST /v2/sync/roster`, `POST /v2/sync/log/push` and `POST /v2/sync/checkpoints`) with `503 ed25519_unavailable` before the body is read, while reads and health still work. Only when an operator sets `REQUIRE_ED25519=false` do signatures fall back to being **recorded**: every other check above still runs, nothing is verified for authenticity, and clients (which verify every op, entry and checkpoint themselves) remain the enforcement point. A signature that is checked and fails is always refused. `REQUIRE_ED25519=false` is for local development only: while it is set, every v2 write addressed to a host other than `localhost`, `127.0.0.1` or `[::1]` answers `503 dev_signatures_refused` (`src/v2/dev-host.ts`), and the self-hosted build will not start with it on a non-loopback origin.

### Checkpoint floor (rollback guard)

A device posts its `SignedCheckpoint`. Accepted when: the device is in the roster and active, the signature verifies (if the runtime can), `server_seq` is within the log and `chain_link` is the stored link there, `roster_hash` is the stored roster hash at `roster_seq`, the counter rises, and the position does not fall (`409 checkpoint_stale`, `checkpoint_fork` for a different checkpoint at one counter, `checkpoint_regression`, `checkpoint_ahead_of_log`, `checkpoint_chain_mismatch`, `checkpoint_roster_mismatch`; the identical checkpoint again is accepted without effect). The accepted `server_seq` is that device's **floor**, stored in `v2_devices`. `heads_digest` is stored, not checked: the worker cannot read item state.

`GET /v2/sync/log` refuses to answer when the log head is below the highest floor of any device of the account: `409 log_behind_checkpoint`, nothing served. A restored backup or truncated log therefore cannot be presented as current; the cursor handed out (`head_seq`) is never below an acknowledged checkpoint. A pull from an older `after` (a device catching up) is served normally. The response reports `floor` (the named `device`'s, 0 without `device`) and `account_floor` (the highest of any device). `device` is advisory because the token authenticates the account, not the device; it also makes a pull for an already revoked device answer `409 device_revoked`.

Limit: the guard binds the worker to what it was told. It does not stop a worker that was never told (a client with no checkpoint, a restored database that also restores the checkpoints). Fork detection stays with the clients' pinned checkpoints.

## Pairing, device sign-in and recovery (/v2/pair, /v2/device, /v2/recovery)

Routes for enrolling a new device, written against the RightPass client (`web/src/enroll/transport.ts`). The new or recovering device has no sync token, so these routes carry their own credentials, a per-address and per-account request budget (D1 counters in `v2_throttle`; the address is stored only as a truncated hash) and a body size limit. Times are unix milliseconds. The recovery routes name no app: they serve `RECOVERY_APP` (default `rightpass`), which must be in `ALLOWED_APPS`. The browser calls these cross-origin, so the web vault's origin must be listed in `WEB_ORIGINS` (see Limits).

| Route | Credential | Answer |
| --- | --- | --- |
| `POST /v2/pair/{slot}` `{secretHash}` | sync token (the approver) | `201 {expiresAt}`; `200` for an identical repeat; `409 slot_taken` |
| `POST /v2/pair/{slot}/messages` `{from, kind, body}` | `Pair <secret>` (`from: "new"`) or sync token of the slot's account (`from: "approver"`) | `201 {n}`; `404 slot_unknown`, `410 pair_expired`, `401 invalid_secret`, `403 slot_forbidden`, `409 request_exists` / `mailbox_full`, `413` |
| `GET /v2/pair/{slot}/messages?after=n` | same | `{messages:[{n,from,kind,body}], expiresAt}`: the other side's messages after `n` |
| `DELETE /v2/pair/{slot}` | same | `200 {deleted}` |
| `POST /v2/device/challenge` `{account, device}` | none | `{challenge, audience, expiresAt}` for any account and device |
| `POST /v2/device/session` `{account, device, challenge, signature}` | none | `{token, expiresIn}`: a sync token of 10 minutes; every failure `401 device_refused`. The token names the device: once it is revoked every route answers `401 device_revoked`. `/v2/files` and `/v2/recovery/register` refuse a backend token (`401 device_token_needed`) once the account has a device list |
| `POST /v2/recovery/challenge` `{account, lookup}` | none | `{challenge, audience, expiresAt}` for any account and lookup |
| `POST /v2/recovery/session` `{account, lookup, challenge, signature}` | none | `{token, expiresAt, scope:"recovery"}`; every failure `401 recovery_failed`; `429` locked out or limited; `501 signature_unavailable` if the runtime has no Ed25519 |
| `POST /v2/recovery/webauthn/challenge` `{account}` | none | `{challenge, audience, expiresAt, credentialIds}` (a decoy id for an account with no authenticator) |
| `POST /v2/recovery/webauthn/session` `{account, challenge, assertion}` | none | as `session` |
| `GET /v2/recovery/bundle` | recovery token | `{meta, roster, generation, statements}` |
| `POST /v2/recovery/enroll` `{entry, statement, newVerifier}` | recovery token | `201 {outcome, generation}`; `403 recovery_consumed`, `422 verifier_reused`, roster refusals as `POST /v2/sync/roster` |
| `POST /v2/recovery/register` `{verifier, meta, generation, webauthn?}` | sync token | `200 {generation}`; `409 generation_regressed`. An absent `webauthn` keeps the stored authenticators; `[]` clears them |

`POST /v2/pair/{slot}` (open), `DELETE /v2/pair/{slot}` and `POST /v2/recovery/register` are not in the client contract. The first two are how the approver creates and ends a mailbox (the slot has to be tied to an account and to the invitation secret by someone who holds the account). `register` is how the verifier, the vault header (`meta`) and the authenticator keys get to the worker; no other route could supply them.

**Pairing mailbox.** A slot lives 10 minutes from the approver's open and then answers `410 pair_expired`. It holds at most 8 messages of at most 512 KiB (characters) and one `request` (only from the new device). The worker stores `secretHash`, the SHA-256 of the 16 bytes the 32 hex characters of the invitation secret decode to, compares it in constant time, and keeps no other copy. It stores messages as received, in arrival order, adds none, and hands each side only the other side's messages. Once the new device fetches a `bundle` message the slot is cut to one more minute (a retried poll still works). Slots sit on the shard chosen by `SHA-256("pair-slot|slot")`, because the new device's URL names no account. Limits: 120 requests per minute per address for the new device (the approver is under the normal account budget), 20 opens per address and 10 per account per minute, 10 `request` messages per address and per account per minute.

**Recovery.** The worker stores a verifier, an Ed25519 public key, never the recovery code. A challenge is 32 random bytes, bound to the account and lookup, deleted when presented (one use, whatever the outcome) and valid 2 minutes. `session` verifies the Ed25519 signature over `"rightpass-recovery/1 proof\0" + ["rightpass-recovery/1", account, lookup, challenge, audience, expiresAt].join("\n")` with the stored verifier; `audience` is this worker's own origin. The lookup id is only signed and bound to the challenge: verifiers are per account, because after a recovery the next lookup id is not sent to the worker. Failures (unknown account, unknown or reused or expired challenge, wrong lookup, no verifier, bad signature) all answer `401 recovery_failed` and do the same work. Five failures lock the account out for a minute, doubling per further failure up to a day (a quiet day resets it), plus 20 attempts per account and 30 per address per minute. A lockout also blocks the real owner while it lasts; that is the price of a per-account lockout, and the code has at least 128 bits, so guessing is not what it protects against.

The recovery token is 32 random bytes (base64url); only its SHA-256 is stored, on the shard chosen by that hash. It lasts 15 minutes and `bundle` and `enroll` accept it and nothing else; the sync routes reject it as not a sync token, and recovery routes reject a sync token. `enroll` consumes one use of the code: it claims the account row (`active` to `claimed`, exactly one racing caller wins), appends the roster entry through the same checks as `POST /v2/sync/roster` (chain, signer, key reuse, signatures), then stores `newVerifier`, raises `generation` by one and appends the `statement` to `statements`, in one statement. A refused entry releases the claim. A worker that dies between claim and finish leaves the row `claimed`, which fails closed: no sign-in until a signed-in device calls `register` again. The recovering browser is on the device list by then and does that itself. The old session and every session of the old generation stop working. A new verifier equal to the stored one is refused (`verifier_reused`). The worker does not parse the statement and cannot tell that `newVerifier` is a valid key.

**WebAuthn.** `register` stores per authenticator its credential id, SubjectPublicKeyInfo key (ES256 or RS256), relying-party id and exact origin. `webauthn/session` verifies the assertion with WebCrypto: credential id, `clientDataJSON` type `webauthn.get`, the challenge this worker issued (single use), the registered origin and no `crossOrigin`, the `rpIdHash` of the registered rp id, user presence and user verification flags, the signature over `authenticatorData || SHA-256(clientDataJSON)`, and a signature counter that does not fall. Attestation is not checked: the key is vouched for by the signed-in device that registered it.

**Trusted, not verified.** The worker never sees the code, the password or the Secret Key, and cannot check what the roster entry's pairing proof, the statement or the vault header mean; clients verify them (the roster against the Emergency Kit anchor). The first `register` is accepted from whoever holds the account's sync token, as the first roster entry is.

## Authentication

HS256 JWT minted by the account backend (design issue 7, not in this package). Claims: `sub` = account id, `app`, `aud` = `rightkit-sync`, `scp` = `sync`, `iat`, `exp` (lifetime at most 24 h; the design uses 1 h). `app` and the account id come only from the token, so a caller cannot address another tenant. `SYNC_JWT_SECRET` signs; `SYNC_JWT_SECRET_PREVIOUS` is also accepted during rotation. `ALLOWED_APPS` lists the apps enabled on this deployment. `/v2` uses the same token; the op, roster entry and checkpoint `account` must equal `sub` (`account_mismatch`). The `/v2/sync` routes have no bounded-auth path of their own: every route except health runs through `authenticate` and `admit`. `/v2/pair` and `/v2/recovery` are the exception (previous section): their credentials are an invitation secret and a recovery proof or token, and the approver and `register` calls still use the sync token.

## Limits

Cloudflare limits this worker is designed around (developers.cloudflare.com, checked 2026-10-16):

| Cloudflare limit | Value | How the worker respects it |
| --- | --- | --- |
| D1 database size | 10 GB per database (500 MB on free) | Accounts are spread over `SHARD_COUNT` databases (Sharding) |
| D1 databases per account | 50,000 | One database per shard; `SHARD_COUNT` is at most 64 |
| D1 queries per Worker invocation | 1,000 (50 on free) | A save is `N + 7` statements at most (below); `max_save_records` is 40 on free; cron work is budgeted |
| Bound parameters per query | 100 | The widest statement binds 12 |
| Max row size | 2 MB | Records are capped at 1 MiB; bodies above `BLOB_SPILL_BYTES` go to R2. Log ciphertext is at most 512 KiB and stays inline |

Worker settings:

| Setting | Default | Notes |
| --- | --- | --- |
| `SHARD_COUNT` | 1 (4 in `wrangler.toml`) | Number of D1 shards, 1 to 64, bindings `DB_0 .. DB_{SHARD_COUNT-1}` |
| `CF_PLAN` | `free` | `free` or `paid`. Selects the default save size and the cron query budget (50 or 1,000) |
| `MAX_SAVE_RECORDS` | 40 on `free`, 100 on `paid` | Optional override, 1 to 100. Also reported by health as `max_save_records`; it is the ops-per-push limit of `/v2` too |
| `RATE_LIMIT_PER_MINUTE` | 1200 | Per account, fixed 60 s window, D1 counter on the account's shard. A save or a push costs its record or op count. 429 with `Retry-After` |
| `FILE_STORAGE_CAP_BYTES` | 1073741824 | Sealed attachments per account (`/v2/files`, at most 1000 files). Needs the R2 binding |
| `ACCOUNT_STORAGE_CAP_BYTES` | 52428800 | Stored ciphertext per account across zones and the operation log. Growth beyond it is refused per record or op; v1 tombstones always pass |
| `BLOB_SPILL_BYTES` | 65536 | Larger bodies go to R2 under `{app}/{account}/{zone}/{sha256(name)}/{sha256(body)}` (v1 only) |
| `TOMBSTONE_COMPACT_DAYS` | 90 | See compaction |
| `WEB_ORIGINS` | unset | Comma-separated exact origins (for example `https://vault.example`) that may call `/v2` from a browser. Each entry must be a bare `https://` origin (or `http://` loopback for dev) with no wildcard, path, query, or credentials. In `DEPLOYMENT_MODE=single-owner`, at most one exact `vault.` origin separate from the `api.` origin is permitted (wildcards or multi-origin lists fail closed). For an `Origin` on the list (and distinct from the API's own origin), the worker answers an `OPTIONS` preflight on `/v2/*` with 204 and sends the allowlisted `Access-Control-Allow-Origin` and `Vary: Origin` on every `/v2` response, errors included (`Allow-Methods: GET, POST, DELETE`, `Allow-Headers: authorization, content-type, x-rightkit-sha256`, `Max-Age: 600`). Never `*`, never reflects an arbitrary `Origin`, never sends `Access-Control-Allow-Credentials` (bearer-only auth). `/v1` is not covered |
| `RECOVERY_APP` | `rightpass` | App id of the accounts served by `/v2/recovery` and `/v2/device`; it must also be in `ALLOWED_APPS` |
| `DEPLOYMENT_MODE` | `multi-tenant` | `multi-tenant` or `single-owner`. In `single-owner` mode, `SHARD_COUNT` is forced to `1`, `MAX_SAVE_RECORDS` defaults to `35` on the free plan, `WEB_ORIGINS` accepts at most one exact origin, and every authenticated route enforces the claimed owner row in `v2_deployment_owner` |
| `OWNER_ACCOUNT_ID` | unset | Optional pinned account id for `single-owner` mode; when set, only this account id may claim or sync |
| `ENROLMENT_CLAIM_SECRET` | unset (Worker secret) | 256-bit deploy-time one-time secret required by `POST /v2/owner/claim` on a fresh `single-owner` deployment; fails closed (`503 claim_not_configured`) when unset |

Statement cost per request (each statement in a `batch()` counts as a query):

| Request | D1 statements | Round trips |
| --- | --- | --- |
| any authenticated request | 2 (admission: erase marker and rate counter) | 1 |
| prepare, point read, changes | 2 | 1 |
| save of N accepted records | 3 prefetch + N writes + 1 zone `seq` bump = `N + 4` | 2 |
| save, extra when a concurrent writer won a race | +1 re-read | +1 |
| v2 push of N ops | 4 prefetch + N inserts = `N + 4` (+1 re-read after a race) | 2 |
| v2 roster append | 6 prefetch + 2 writes (+1 re-read after a race) | 2 |
| v2 checkpoint | 4 prefetch + 1 write (+1 re-read after a race) | 2 |
| v2 log pull, roster list | 4 / 2 | 1 |
| pair open / post message / poll | 2 admission + 1 address + 1 account + 3 write / 2 admission or 1 address, 1 read, 2 write (+2 counters for `request`) / the same admission, 2 read | 3 / 3 / 2 |
| recovery challenge / session / bundle | 1 address + 2 gate + 2 / 1 address + 2 gate + 2 take + 1 failure or 2 success / 1 address + 1 session + 2 read | 3 / 4 / 3 |
| recovery enroll | 1 address + 1 session + 1 read + 1 claim + roster append (6 + 2) + 1 finish + 1 delete | 7 |
| erase | 1 marker + 11 per shard | 1 + `SHARD_COUNT` |

So a save costs at most `N + 2 + 4 + 1 = N + 7` statements per invocation: 47 for 40 records (free limit 50), 107 for 100 (paid limit 1,000); a v2 push costs the same at most (`N + 2 + 4 + 1`). On the free plan `max_save_records` must stay at 43 or below; the default is 40. Erase costs `2 + 1 + 11 x SHARD_COUNT` statements, so on the free plan `SHARD_COUNT` must stay at **4** or below (it was 15 before the v2 tables and 7 before the pairing and recovery tables; the shipped 4 is exactly at the limit, 47 of 50). A larger `SHARD_COUNT` needs the paid plan. The daily housekeeping costs 6 statements per shard. R2 calls for large bodies are subrequests and count against the Workers subrequest limit separately; keep spilled bodies rare on the free plan.

The numbers above are Cloudflare's published limits on 2026-10-16, not measured here. Re-check them before changing plan or shard settings.

## Sharding

Each `(app, account)` lives in exactly one D1 database, chosen by `SHA-256("app|account_id")`, first 32 bits big endian, modulo `SHARD_COUNT` (`src/shards.ts`). Everything for the account is in that database: zones, records, the v2 log, roster and devices, rate-limit counters and the erase marker. A request therefore touches one database and `seq` and the version checks stay per-database transactions. The bindings are `DB_0 .. DB_{SHARD_COUNT-1}` and the schema (`migrations/`) is identical on every shard. `pnpm migrate:local` and `pnpm migrate:remote` apply it to every binding declared in `wrangler.toml` (the script refuses a mismatch with `SHARD_COUNT`).

Why a hash and not a routing table: a routing table in a control database adds a query to every request, makes that database a single point of failure and a hot spot, and needs its own sharding story. A pure function needs nothing and cannot disagree with itself between Worker instances. What it costs is that `SHARD_COUNT` is part of the data layout.

**Changing `SHARD_COUNT` on a deployment that holds data re-routes most accounts and makes their data invisible until it is moved.** Plan for it before launch:
1. Pick `SHARD_COUNT` for the lifetime of the deployment: 4 shards give 40 GB of headroom on paid databases (2 GB on free), well past the 50 MB per-account cap times the expected accounts. Over-provisioning shards is cheap (each is an empty database).
2. To grow later, deploy a migration job first: for every account on every old shard, copy its `zones`, `records`, `rate_limits`, `v2_log`, `v2_roster`, `v2_devices`, `v2_recovery` and `v2_recovery_tokens` rows (pairing slots and recovery session tokens are placed by slot id and token hash, not by account, and live minutes; let them expire) to the shard the new count assigns it, verify row counts (and, for `v2_log`, that `seq` is still gap-free and the head link is unchanged), switch `SHARD_COUNT`, then delete the originals. Quiesce writes for the account during the copy (an erase marker plus 401 is not suitable; use a maintenance flag in the deployment). R2 keys do not depend on the shard and need no move.
3. Erase deletes the account's rows on every shard, so a stray copy left by an interrupted migration cannot survive an account erase.

No migration tool ships in this package; it is deliberately a one-off per deployment.

## Account erase (#147)

`DELETE /v1/sync/account` with `x-rightkit-confirm: erase-account`, called with the account's own sync token (the account backend mints one on account deletion). Once the account has a device list the token must be of a device still on it, or carry the claim `act: "erase"`: the backend mints that one only when the owner deletes the account, and it opens no other route. Without a device list (`rightkit-sync-http/1` accounts) any token of the account works, as before. Order: write an erase marker on the account's home shard (revokes every token issued at or before now), delete the account's R2 bodies by prefix, delete `records`, `zones`, `rate_limits`, `v2_log`, `v2_roster`, `v2_devices`, `v2_pair_messages`, `v2_pair_slots`, `v2_recovery`, `v2_recovery_tokens` and the account's `v2_throttle` rows on every shard, sweep R2 again. Response `{erased:{records,zones,blobs,log_ops}}` (summed over shards; `log_ops` is new and additive). It stays callable with the now-revoked token, so a partial failure can be retried; repeating it is a no-op. A token issued after the erase works again, so the same account can start over (with an empty roster and log). Markers are pruned after 7 days (longer than any token lifetime). Tokens are issued in whole seconds, so a token minted in the same second as the erase is also revoked.

## Tombstone compaction (#147)

The `scheduled` handler (cron in `wrangler.toml`) runs daily. Tombstones older than `TOMBSTONE_COMPACT_DAYS` are visited shard by shard (starting shard rotates daily) and marked compacted. Compaction keeps the small sealed `enc` of a tombstone: only an R2 body (a tombstone saved with a body above `BLOB_SPILL_BYTES`) is dropped. This is a security property, not a size tweak: the client authenticates a tombstone by opening its `enc`, and a tombstone without one would let a malicious or compromised server delete client data with an unauthenticated deletion. Tombstones are never deleted, because the engine needs them to block re-import.

When an R2 body is dropped, the zone's `floor_seq` is first raised to the highest such `seq`; a cursor below it gets 410 `token_expired` and the client replays from the start. A tombstone with an inline `enc` changes nothing a client holds, so compaction only marks it and the floor is not raised. `seq` and `change_tag` do not change. A later rewrite of a compacted record clears the mark. The same run prunes rate-limit windows older than an hour and expired erase markers on every shard.

The cron invocation has one D1 query budget (50 on `free`, 1,000 on `paid`) shared by housekeeping (2 statements per shard) and compaction (1 select plus at most 2 statements per candidate). When the budget runs out the run stops and the next day's run, which starts on a different shard, continues.

The v2 log is not compacted: it is append-only and the chain must stay verifiable from the start. Retention of the log (and so of tombstone collection, which the client coordinates through checkpoints) is a later decision; the account storage cap is the only bound on it today.

Client contract: after replay, a tombstone whose R2 body was dropped arrives with `enc: null`. `EncryptingBackend` passes a record with `deleted_at` set and no `enc` through as a deletion (`HTTP-PROTOCOL.md` section 4); a client that authenticates tombstones will treat that one as unauthenticated, so keep tombstone bodies small enough to stay inline (they carry only an id).

## Schema

`migrations/0001_init.sql` creates `zones` (per-zone `last_seq`), `records` (primary key `(app, account_id, zone, name)`, `seq`, `version`, `updated_at`, `deleted_at`, `enc` or `r2_key`, `size_bytes`) and `rate_limits`. `migrations/0002_erase_and_compaction.sql` adds `zones.floor_seq`, `records.compacted_at` and `erased_accounts`. `migrations/0003_account_log.sql` adds `v2_roster`, `v2_devices` (public key, revoked flag and each device's newest checkpoint) and `v2_log` (additive: no v1 table changes). `migrations/0004_pair_and_recovery.sql` adds `v2_pair_slots` and `v2_pair_messages` (opaque mailbox, expiry), `v2_recovery` (verifier, generation, state, vault header, statements, authenticator keys), `v2_recovery_tokens` (single-use challenges and hashed session tokens) and `v2_throttle` (address and account counters, recovery lockout), also additive. The code requires all four on every shard. A save writes its records and bumps `zones.last_seq` in one D1 batch (a transaction): the k-th write takes `seq = last_seq + k` and the last statement of the batch sets `last_seq = last_seq + N`, so `seq` is gap-tolerant (a write that lost a race leaves a gap) but never out of order. The v2 log is different: it has no counter row, `seq` is `MAX(seq) + 1` inside the insert and must equal the seq the client asked for, so it is gap-free by construction.

## Differences from the spec

Compared with `crates/rightkit-sync/HTTP-PROTOCOL.md` as of 2026-10-16:

- Save size: the spec says at most 100 records. This worker accepts at most `max_save_records` (40 by default on the free plan) and answers `400 bad_batch` above it. A client must split larger saves, or read `max_save_records` from health.
- Health: the worker adds `max_save_records` to the health body. The spec says clients ignore unknown members (section 6), so this is compatible, but the spec does not list the member.
- Save atomicity: the spec calls save non-atomic. The worker writes all accepted records of one save in one transaction (all or nothing at the storage level), still reporting one outcome per record. If that transaction fails, the whole request fails with `500 internal` and no record is written (clients treat it as `Transient`).
- Duplicate names in one save: the spec is silent; the worker answers `invalid_record` for the second occurrence.
- Compaction: the spec says a server MAY drop `enc` on old tombstones. This worker never drops an inline `enc` (see above); the spec's compaction paragraph describes the weaker behavior and should say that a tombstone's sealed `enc` is kept.
- 503 `Retry-After`: this worker never answers 503; Cloudflare platform errors reach clients as 5xx without a code.
- Browser access: CORS exists only for `/v2` and only for origins in `WEB_ORIGINS` (see Limits); `/v1` still sends no CORS headers.
- `/v2` is not part of `HTTP-PROTOCOL.md`. It adds 409 (conflicts: `seq_taken`, checkpoint and log-rollback codes) and 422 (a refusal that no retry changes) answers; a v1 client never sees them.

## Deploy

1. Create `SHARD_COUNT` D1 databases (`rightkit-sync-0` ...) and the R2 bucket, and put their ids in `wrangler.toml` (placeholders only are committed). The `DB_n` binding names and `SHARD_COUNT` must agree.
2. Set `CF_PLAN` (`free` or `paid`).
3. `wrangler secret put SYNC_JWT_SECRET` (and the same key in the account backend).
4. `pnpm migrate:remote` (applies `0003_account_log.sql` and `0004_pair_and_recovery.sql` to every shard; do this **before** deploying this version, because erase and `/v2` need the new tables), then `pnpm deploy`.

Rolling back the code leaves the v2 tables in place and unused; they are never read by v1 routes.

## Develop

`pnpm typecheck` checks the Worker. `pnpm build:selfhost` compiles the Worker and the self-hosted build to `dist/` (`tsconfig.selfhost.json`). `pnpm test:selfhost` compiles and runs `test/selfhost/**/*.test.mjs` with `node:test`: offline, on synthetic data, through the self-hosted adapter. It covers account and app isolation (reads, lists, writes, erase, R2 bodies), the storage and rate caps at and past the limit, one order for concurrent appends with no lost op, a repeated op id stored once, roster atomicity, bad signatures, expired, replayed, forged and locked-out recovery proofs, the development-host refusal, and the compaction run. The v2 end-to-end cases still to write against a real D1 (`wrangler dev`): a checkpoint at a link the log does not have; a pull after the log is truncated below an acknowledged checkpoint (`log_behind_checkpoint`).

## Self-hosted build (`src/selfhost/`)

The same Worker, run by one Node process on one host. Nothing in `src/` changes for it; `src/selfhost/` supplies the bindings and the HTTP front:

- `DB_0 .. DB_{SHARD_COUNT-1}`: `SqliteD1` over Node's built-in `node:sqlite`, one file per shard in `SELFHOST_DATA_DIR/shard-<n>.sqlite`. It implements exactly the calls the Worker makes: `prepare`, `bind`, `first`, `all`, `run` and `batch`. A batch is one `BEGIN IMMEDIATE` transaction; a failing statement rolls the whole batch back.
- `BLOBS`: `DirBlobStore` in `SELFHOST_DATA_DIR/blobs/` for the R2 calls the Worker makes (`get`, `put`, `delete`, `list` by prefix). A file is named by the SHA-256 of its object key, so a key never becomes a path; the key sits in a sidecar file for listing.
- Migrations: the files in `migrations/` are applied to every shard at start, each in its own transaction, and recorded in `schema_migrations`. A migration that fails leaves its shard unchanged.
- HTTP: `node:http`, bound to `127.0.0.1` unless `SELFHOST_HOST` says otherwise. It expects a TLS-terminating proxy in front. Each request URL is built from `SELFHOST_PUBLIC_ORIGIN`, never from the `Host` header, and recovery proofs bind to that origin, so it must be the address clients use. Bodies are read up to 8 MiB.
- Compaction: the Worker's `scheduled()` (housekeeping and tombstone compaction) runs on an unref'd timer every `SELFHOST_COMPACT_HOURS`.

Run it (after `pnpm install` and `pnpm build:selfhost`):

```sh
SELFHOST_DATA_DIR=/var/lib/rightkit-sync \
SELFHOST_PUBLIC_ORIGIN=https://sync.example.org \
SYNC_JWT_SECRET=... \
ALLOWED_APPS=rightpass \
node dist/selfhost/main.js
```

| Variable | Required | Default | Meaning |
| --- | --- | --- | --- |
| `SELFHOST_DATA_DIR` | yes | | Directory for the shard files and `blobs/` |
| `SELFHOST_PUBLIC_ORIGIN` | yes | | `https://host`, or `http://127.0.0.1:<port>` for loopback only; no path |
| `SELFHOST_HOST` | no | `127.0.0.1` | Bind address. Anything else is the operator's decision |
| `SELFHOST_PORT` | no | `8787` | `0` picks a free port |
| `SELFHOST_COMPACT_HOURS` | no | `24` | Hours between scheduled runs, 1 to 744 |
| `SELFHOST_CLIENT_IP_HEADER` | no | | The header your proxy writes the client address to, for example `x-forwarded-for`; the last address in it counts. Unset, every client behind the proxy shares one address limit. A `cf-connecting-ip` sent by a client is always ignored |
| `SYNC_JWT_SECRET` | yes | | HS256 key of the account backend, at least 32 characters. Never printed |
| `SYNC_JWT_SECRET_PREVIOUS` | no | | Accepted during rotation |
| `ALLOWED_APPS` | yes | | Comma-separated app ids |
| `SHARD_COUNT` | no | `1` | 1 to 64. Changing it on data already written needs a data move (Sharding) |
| `CF_PLAN`, `MAX_SAVE_RECORDS`, `RATE_LIMIT_PER_MINUTE`, `ACCOUNT_STORAGE_CAP_BYTES`, `FILE_STORAGE_CAP_BYTES`, `TOMBSTONE_COMPACT_DAYS`, `BLOB_SPILL_BYTES`, `WEB_ORIGINS`, `RECOVERY_APP` | no | as in Limits | Same meaning as on the Worker |
| `REQUIRE_ED25519` | no | on | `false` only for local development, with a loopback `SELFHOST_PUBLIC_ORIGIN`; otherwise the process refuses to start |

Limits of this build: one process and one disk, with no replication and no backup of its own. Durability is whatever the host's disk and backups give. The Cloudflare limits in "Limits" do not apply to it, and nothing here was measured against production load. It needs a Node version with the built-in `node:sqlite` module (the RightKit runtime is Node 26). The decision behind the storage layout is `docs/ADR-SYNC-WORKER-STORAGE.md` at the repository root.

## Single-owner user-owned Cloudflare deployment

A personal vault app (such as Ward) deploys this same Worker directly into the **user's own Cloudflare account** so that Orthic hosts no user vault and no sync service.

### Distribution decision (recorded)

- **Decision:** Distribute `@rightkit/sync-worker` from RightKit as a **versioned release bundle and publishable CLI package** (`packages/sync-worker`: Worker source `src/`, SQL `migrations/`, single-owner template `wrangler.single-owner.toml`, and CLI `scripts/cf-deploy.mjs`).
- **Rule 2.1 boundary:** Consuming apps (such as Ward) ship **zero Worker source code**. An app repo contains only a declarative JSON naming/config file (schema `rightkit-sync-cf-config/1`, e.g. Ward's `deploy/cloudflare/ward-cloudflare.json`) and a plain-language deploy guide that invokes RightKit's `cf-deploy.mjs`.
- **Rationale:** Keeping Worker code, migrations, backup verification, and Cloudflare CLI automation in one RightKit package prevents drift across apps, ensures every consumer gets security fixes and additive migrations together, and preserves the conformance boundary for swapping in the future Rust Cloudflare carrier behind the same protocol witness suite.

### Single-owner deployment profile (`wrangler.single-owner.toml`)

Configured for Cloudflare's **free plan** with zero multi-tenant shard routing:

- **One D1 database (`DB_0`)** and **`SHARD_COUNT = "1"`** (no SHA-256 shard routing needed; `shardIndex` short-circuits to `0`).
- **One R2 bucket (`BLOBS`)** for sealed attachments (`/v2/files`) and spilled v1 bodies.
- **`DEPLOYMENT_MODE = "single-owner"`**, **`CF_PLAN = "free"`**, **`MAX_SAVE_RECORDS = "35"`**:
  - Single-owner admission adds 1 D1 statement (`SELECT app, account_id FROM v2_deployment_owner WHERE singleton = 1`) to the existing admission batch (zero extra round trips).
  - Worst-case push of 35 ops uses `4 (admission + device + owner) + 4 (prefetch) + 35 (inserts) + 1 (race re-read) = 44 <= 50` D1 statements per invocation.
  - Account erase uses `1 + 11 = 12 <= 50` D1 statements.
  - Default storage caps (`ACCOUNT_STORAGE_CAP_BYTES = 262144000` / 250 MiB, `FILE_STORAGE_CAP_BYTES = 1073741824` / 1 GiB) stay comfortably inside Cloudflare's free D1 (500 MB) and R2 (10 GB) tiers.
- **CPU budget per route (free plan limit: 10 ms CPU/invocation):**
  - `GET /v2/sync/health`: 0 D1 queries, 1 WebCrypto Ed25519 probe.
  - `GET /v2/sync/log` / `GET /v2/sync/roster`: 1 D1 batch (3–6 statements), no signature verification.
  - `POST /v2/sync/log/push` (up to 35 ops): 2 D1 batches + N Ed25519 verifications + N SHA-256 chain links.
  - `POST /v2/owner/claim`: 1 D1 batch (3 statements) + 1 Ed25519 verification + 1 HMAC-SHA256 JWT sign.
  - **Measurement status:** Live Cloudflare Workers edge CPU time per route is **not run** yet; pending Cloudflare test credentials to measure and record real edge timings against the 10 ms free-plan ceiling.

### Strict bearer-only auth and separate origins (`api.` vs `vault.`)

- **Bearer-only authentication:** Every protected route requires `Authorization: Bearer <jwt>` (or `Authorization: Claim <secret>` on `/v2/owner/claim` / `Authorization: Pair <secret>` on `/v2/pair/*`). Cookies, query-string tokens, and Basic auth are never accepted; `Set-Cookie` and `Access-Control-Allow-Credentials` are never sent.
- **Separate origins & exact single-origin CORS:** The sync API lives on its own origin (`https://api.<domain>`) and the static web vault lives on a separate origin (`https://vault.<domain>`). In `single-owner` mode, `WEB_ORIGINS` accepts **at most one** validated bare `https://` origin (or `http://` loopback for local dev). Wildcards (`*`), multi-origin lists, `null`, malformed URLs, or matching the API's own origin all fail closed with no `Access-Control-Allow-Origin` header. Arbitrary `Origin` headers are never reflected; `Vary: Origin` is emitted on `/v2/*` when `WEB_ORIGINS` is active.

### First-owner enrolment claim (`POST /v2/owner/claim`)

A fresh user-owned deployment has no external account backend. To ensure the user's first device claims the deployment and no unauthenticated third party who discovers the URL can claim it:

1. Migration `0005_single_owner_claim.sql` adds `v2_deployment_owner` with `singleton INTEGER NOT NULL PRIMARY KEY CHECK (singleton = 1)`. SQLite/D1 enforces at most one owner row per deployment.
2. During deploy, `scripts/cf-deploy.mjs` generates a random 256-bit `ENROLMENT_CLAIM_SECRET` and uploads it as a Cloudflare Worker secret (never committed to `wrangler.toml`), printing it once to the deployer.
3. Until claimed, every authenticated sync route returns `403 deployment_unclaimed`.
4. The first device submits `POST /v2/owner/claim` with header `Authorization: Claim <ENROLMENT_CLAIM_SECRET>` and body `{ app?, entry }` where `entry` is its Ed25519 self-signed root `RosterEntry` (`seq = 1`).
5. The Worker verifies the claim secret in constant time (SHA-256 of both sides) before inspecting claim state (uniform `401 claim_refused` on any missing/wrong secret; `503 claim_not_configured` if the secret is unset), verifies the Ed25519 root signature, and atomically writes `v2_deployment_owner`, `v2_roster`, and `v2_devices` in one D1 batch.
6. **One-time lock invariant:** Once `v2_deployment_owner` holds a row, any subsequent `POST /v2/owner/claim` returns `409 deployment_already_claimed`, mutates nothing, and mints no token — even if the original `ENROLMENT_CLAIM_SECRET` is presented again. Enrolled devices renew short-lived (10-minute) device-bound bearer tokens via `POST /v2/device/challenge` + `POST /v2/device/session`.
7. Account erase (`DELETE /v1/sync/account`) wipes vault data but leaves `v2_deployment_owner` locked so erasing data never re-opens a deployment to third-party claiming.

### Push-hint vs polling decision (Cloudflare free plan)

- **Decision (v1):** **Adaptive client polling** over `GET /v2/sync/log?after=<cursor>` and `GET /v2/sync/roster?after=<seq>` (no server-side push hints, no Durable Object WebSocket hub, no SSE, no APNs/FCM in v1).
- **Why:**
  - Cloudflare's Workers free plan provides 100,000 requests/day, 10 ms CPU/invocation, and 50 D1 queries/invocation. Long-lived SSE streams are unsuitable for stateless Workers, and persistent WebSocket fan-out requires Durable Objects with Hibernation — adding a second Cloudflare stateful primitive outside `docs/ADR-SYNC-WORKER-STORAGE.md` and requiring paid-plan headroom for reliable fan-out.
  - A personal single-owner account with 2–5 active devices polling only while unlocked/foregrounded (on unlock, focus, post-write, and every 30–60 s while active; zero background polling while locked) uses ~1,500–5,000 requests/day (< 5% of the free-plan 100,000/day allowance) and 6 D1 statements per poll.
  - Zero push-subscription tokens or vendor credentials are stored on the Worker.
- **Revisit trigger:** If sub-second cross-device wake-ups are needed later on paid plans, an optional, content-free wake-up hint (`{head_seq}` only) over a Durable Object WebSocket room can be layered on as an opt-in optimization while keeping cursor polling as the authoritative mechanism.

### One-command deploy, upgrade, rollback, and ciphertext backup/restore (`scripts/cf-deploy.mjs`)

All commands accept `--config <path-to-app-config.json>` (for example Ward's `deploy/cloudflare/ward-cloudflare.json`) and `--dry-run`:

```sh
# 1. Fresh single-owner deploy (creates D1 DB + R2 bucket, applies migrations, sets secrets, deploys)
node scripts/cf-deploy.mjs deploy --config /path/to/ward-cloudflare.json --domain example.com

# 2. Zero-data-loss upgrade (applies additive migrations first, deploys new Worker, checks /v2/sync/health)
node scripts/cf-deploy.mjs upgrade --config /path/to/ward-cloudflare.json --state-dir .sync-deploy/ward-sync-api

# 3. Rollback Worker code (additive D1 migrations remain safely in place)
node scripts/cf-deploy.mjs rollback --config /path/to/ward-cloudflare.json --state-dir .sync-deploy/ward-sync-api

# 4. Export ciphertext backup (rightkit-sync-backup/1: SHA-256 verified tables + sealed blobs, zero secrets)
node scripts/cf-deploy.mjs backup --config /path/to/ward-cloudflare.json --mode cloudflare --state-dir .sync-deploy/ward-sync-api --out ./backup-2026-12-27

# 5. Verify & restore ciphertext backup into a fresh deployment
node scripts/cf-deploy.mjs restore --config /path/to/ward-cloudflare.json --mode cloudflare --state-dir .sync-deploy/ward-sync-api-new --in ./backup-2026-12-27
```

Backup/restore also supports `--mode selfhost --data-dir <dir>` using `src/selfhost/backup.ts`, verifying every table SHA-256, every blob SHA-256, gap-free `v2_log` hash-chain links, and `v2_devices` checkpoint floors before touching a fresh target database.
