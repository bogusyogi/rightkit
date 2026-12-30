# rightkit-account-client

The one client of the account service (`rightkit-account-service`), for the web (through WASM), the desktop and the phones. The password never leaves it; the service gets an Argon2id verifier.

- `sign_up(&transport, email, password)` → `account_id`
- `sign_in(&transport, email, password, totp_code)` → `SignedIn {account_id, sync_worker_url, access_ticket, ticket_expires_at}`

`Transport` is one blocking `post` that must not follow redirects. An asynchronous caller uses `sign_up_request`/`read_sign_up` and `sign_in_request`/`read_sign_in`. `ClientError::code()` is stable. The caller refuses an account password equal to the master password.
