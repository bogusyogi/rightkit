# rightkit-control 0.6.10 registry consumer

Standalone consumer, outside the workspace, pinning `rightkit-control =0.6.10` exactly, with its default features. It installs the crate from the sealed archive through the offline directory registry and runs `src/main.rs`, which exits non-zero on the first failed assertion.

The record it checks was signed once by a throwaway P-256 key whose private half was discarded. Its machine id and account are made up; no real computer is named.

## What it proves

- The pass. `pass::verify_with_keys` returns the pass for each app the record names, on the named machine and account, up to and including the second of its expiry, and returns the expiry it read.
- Each refusal by name: `AppNotListed`, `OtherMachine`, `OtherAccount`, `Expired` one second past the expiry, and `BadSignature` for one byte changed in the record or in the signature.
- The owner keys. `pass::OWNER_KEYS` is not empty, and `pass::verify` refuses a record signed by any other key.
- The record. `PassRecord::parse` refuses another schema, an unknown field and an empty app list; an impossible date and a short machine id are `Malformed` when read.
- The machine. On Windows `pass::machine_facts` returns a machine id and an account SID and `pass::pass_path` ends in `RightKit\owner-pass`; elsewhere they return `Missing` and `None`.

## What it deliberately does not prove

- A pass signed by a real security chip: the private key never leaves the Dell.
- The control service hosting either door inside a running app. It checks only that `owner_session()` is `None` in a process the QA runner did not launch.
- That an app refuses to open the owner door without a pass.

## Where the owner door's `storage` order is proved

This consumer hosts no app, so it proves nothing about the owner door's `storage` order
(`Control::readable_storage_keys`, rightkit-control 0.6.5). The `rightkit-qa` registry consumer
(`ci/consumers/rightkit-qa`, scenarios `26a-*`) hosts a real window with rightkit-control 0.6.5 from
the registry and reads its page's `localStorage` through the owner door: a named key is returned, an
unnamed key and every key of an app that names none are refused with `not_allowed`, and no refusal
carries a value. It runs on Linux and needs an owner pass; see that README.
