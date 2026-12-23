# Changelog

## 0.1.5

- Additive (bogusyogi/coderight#784). `phone_policy` gains `skills.install` (`SkillInstalls`, `SkillOffer`, `SkillInstaller`): a skill a paired phone offers is held on `Asks` until the owner at the computer allows it, and only then handed to the host's own install pipeline. Declined, unanswered or malformed offers install nothing; a retry with the same `clientMsgId` installs once. Not compiled; no host calls it yet.

## 0.1.4

Compiled and clippy-clean on Linux with the pinned Rust 1.99.1; a scratch run checked the lock. Not installed; no journey run. Additive.

- SERVICE-HOSTING H-1, completing the entry point's "start under the circle lock". `host::CircleLock::try_acquire(state_root, host, persistent)` takes the one circle lock (`circle.lock` in the circle state root) without waiting. It returns `Ok(None)` when another host holds it: that host keeps the circle, and there is no takeover. A host must name its app, so `none` is refused. The lock releases on drop or when the process ends.
- `host::circle_host(state_root)` reads who hosts from the holder recorded beside the lock (host, persistent), counting only a live process on this machine. It does not take the lock and is meant for status; the lock itself decides who hosts.
- `rightkit-fs` gains its `json` feature here, so the holder record is written and read. That feature adds no dependency this crate did not already have.

## 0.1.3

- Additive (Prana MSH-1, `docs/SERVICE-HOSTING.md` row H-1, bogusyogi/pulse#835). New `host` module: the circle host role's entry point. `CircleHost` (status, stop with a bounded drain), `ServiceHostStatus` (`service`, `host`, `persistent`), `HostName` (`pulse`, `coderight`, another app id, `none`; validated), `RetryBasis` (only a read, an unsent request or an idempotency-keyed operation may be retried once), `circle_state_root()` (`<data base>/Orthic Labs/DeviceLink/state`), `relay_admit_file()` (`RIGHTKIT_RELAY_ADMIT_FILE`, then the legacy `PULSE_RELAY_ADMIT_FILE`), and the legacy Pulse folder names a migration reads. `migrate_legacy_circle(legacy, target)` moves Pulse's old circle folder to the state root in one rename on one volume, under the caller's circle lock; across volumes it changes nothing (`LeftInPlace`); it never copies, merges, overwrites or deletes. Depends on `rightkit-roots` 0.3.0 and `rightkit-fs`'s `app-dirs` feature. No existing item changed; nothing calls it yet (Prana CIR-2 fills it in CW2b).

## 0.1.2

- `MemberList`, `CircleMember`, `CircleRevoke`, `circle_pairing_id` and `wire::Enc` are `rightkit-device-link-types` 0.1.4's, re-exported under the same paths: one definition for the computer and the phone (pulse#669). Not compiled.

## 0.1.1

- Logic moved from Pulse into this crate (bogusyogi/pulse#643): see the module docs for what each new module holds.

## 0.1.0

- Depends on `rightkit-owner-approvals` 0.1.3 (was 0.1.0). Not compiled.
- Split out of `rightkit-mesh`: the `devicelink` module, with no transport dependency. `PathAggregate::observe` takes any `PathObservation`.
