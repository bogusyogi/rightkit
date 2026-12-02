# rightkit-control

One control service in every Right app (ADR-0005, `docs/design/ADR-0005-one-control-service-in-every-app.md`): a public door for the app's declared product commands and an owner door for QA. The owner door exists only on a computer that holds an owner pass.

Version 0.5.0 adds the service with its two doors. Version 0.4.0 was the owner pass alone.

## The two doors

`rightkit_control::builder(app).product_command(name, f).native_window(label, find).build()` returns a Tauri plugin. An app adds it unconditionally; there is no feature that leaves it out.

| Door | Pipe | Who | What | Opened by |
|---|---|---|---|---|
| Public | `control-<app>` | `right-ctl`, and each app named with `allow_signed_app` | `health` and the app's declared product commands | always |
| Owner | `control-<app>-owner` | the QA runner | driving: viewport, focus, pointer, key, type, wait, dom, ax, screenshot, the lease orders | an owner pass on this computer, plus the run's token on every order |

`allow_signed_app(app, commands, signer)` admits another app to the public door for the listed commands only. Its code signature is checked against `signer` on every call; a name alone admits nothing, and it is never admitted to the owner door.

The owner door has no order that runs caller-supplied code. Without a valid pass no listener of that name exists, the token file is never opened and the session variables are ignored. The pass is read and verified again on every owner order.

The owner door is built on Windows only in this version. On macOS and Linux the crate builds the public door alone and `owner_session()` is `None`. The service sits behind the default feature `service`. A tool that only checks or mints passes depends on the crate with `default-features = false` and links no Tauri. On Windows the service needs one WebView2 binding feature: `wv2-0_39` (Tauri 2.12 and later, a default) or `wv2-0_38` (Tauri 2.11, with `default-features = false`).

The name was used before: `rightkit-control` 0.1.1 to 0.3.0 on crates.io (October 2026) was the desktop input crate that became `rightkit-qa-driver` and then `rightkit-automation`. 0.4.0 and later share nothing with it but the name.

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

The pass check is exercised by the registry consumer `ci/consumers/rightkit-control`. The service was ported from `rightkit-qa`'s embedded control server with `eval`, fixtures, the QA marker and the suite-root override removed; no journey has driven an app through it yet. No tests ship in the crate (E2E-TESTING-STANDARD D7).
