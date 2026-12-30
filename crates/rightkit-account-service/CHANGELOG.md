# Changelog

## 0.1.1

- `CloudflareSetupProvisioner::for_app` installs another app's vault Worker. `service.rs` still serves Ward only.

## 0.1.0

- Request limits count per network (IPv6 by /64) and per IPv6 /48, with a tight limit per network and login on the email routes; a successful sign-in does not clear them.
- Contracts 1.1: `client` feature with `account_pw_verifier`; hex only; `/cf/provision` takes `public_key`, `salt`, `kdf`; `/login/bind`; the Worker host runs the set-up with `apply_over`.
- First version: email, Google and Apple sign-in; access and recovery tickets; Cloudflare provisioning seam and ownership proof.
