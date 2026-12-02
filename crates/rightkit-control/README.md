# rightkit-control

One control service in every Right app (ADR-0005, `docs/design/ADR-0005-one-control-service-in-every-app.md`): a public door for the app's declared product commands and an owner door for QA. The owner door exists only on a computer that holds an owner pass.

Version 0.4.0 is the owner pass alone. The two doors are not in this version.

The name was used before: `rightkit-control` 0.1.1 to 0.3.0 on crates.io (October 2026) was the desktop input crate that became `rightkit-qa-driver` and then `rightkit-automation`. 0.4.0 shares nothing with it but the name.

## The owner pass

A small JSON record with a detached signature:

```json
{"apps":["heardright"],"machine_id_sha256":"<64 hex>","not_after":"2026-12-09T00:00:00Z","os_account_sid":"S-1-5-21-...","schema":"rightkit.owner-pass/1"}
```

The signature is ECDSA P-256 over the record's exact bytes, 64 bytes (`r || s`). The private key is made once in the computer's security chip and cannot be copied out; the public half is compiled into this crate (`pass::OWNER_KEYS`).

`pass::verify(record, signature, &machine_facts, app, now)` returns the pass only when all of these hold, and names the first that does not:

| Refusal | Cause |
|---|---|
| `BadSignature` | no owner key signed these bytes |
| `Malformed` | not the schema, an unknown field, no app, a bad machine id or date |
| `OtherMachine` | the record names another computer |
| `OtherAccount` | the record names another OS account |
| `AppNotListed` | the record does not name this app |
| `Expired` | `now` is after `not_after` |

The signature is checked before the record is parsed. The check reads no file, no environment variable and no network, and depends on no RightKit crate.

`pass::machine_facts()` reads this computer's facts and `pass::pass_path()` gives the one fixed place a pass is read from. Both are Windows-only in this version: on macOS and Linux `machine_facts()` returns `Missing` and `pass_path()` returns `None`, so no pass can verify there.

## Status

Checked without a compile: the Dell's chip-signed pass verifies against the compiled-in key with `openssl`, and a changed byte is refused. The Windows API calls in `pass/facts.rs` have not been compiled on Windows from this repository. No tests ship in the crate (E2E-TESTING-STANDARD D7); the refusal cases above are to be proven by the owner-door journeys.
