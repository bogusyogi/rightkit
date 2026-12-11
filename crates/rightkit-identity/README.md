# rightkit-identity

Identity primitives for Right Suite apps. Not yet published (0.1.0).

- `build_info`: `BuildIdentity` (git rev, dirty flag, profile, channel, UTC stamp, version). Compile-time values come from `build_identity!()` (`option_env!` of `RIGHTKIT_BUILD_PROFILE` and `RIGHTKIT_CHANNEL` only; the commit, the dirty flag and the build time are never compiled in, so one source tree is one build); `with_runtime_override` applies `RIGHTKIT_GIT_REV`, `RIGHTKIT_GIT_DIRTY`, `RIGHTKIT_BUILD_UTC` and the other names at run time. `build_script::emit()` prints the profile and channel variables from a `build.rs`; it runs no `git`.
- `installation`: `InstallationStore` persists an `InstallationIdentity` with an atomic owner-only write. A changed machine binding is reported as `Startup::CloneDetected` and mints a new id. `claim_startup` / `release_claim` detect an unclean previous exit. `host_display_name` normalises a host name.
- `pairing`: canonical transcript encoding, role-separated HMAC confirmation, six-digit confirmation code, `PairingSession` owner-approval state machine, `DeviceGrant`, signed `ResumeTicket`, `ReplayStore`.
- `bearer`: `BearerRegistry` stores only token hashes, compares in constant time, revokes per device, and consults a per-IP `RateLimiter` token bucket before comparing.

Every time-dependent call takes the clock as an argument. Not implemented: transport, UI, cross-device key agreement (the caller supplies the shared secret), persistence of the bearer registry and replay store beyond `serde` snapshots.
