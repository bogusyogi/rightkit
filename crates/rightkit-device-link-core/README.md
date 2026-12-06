# rightkit-device-link-core

The transport-agnostic device link: pairing, the paired-device registry, the device circle, revocation,
resume tickets, per-request authorization, phone policy and the host helpers around them. It has no
iroh, no tokio and no async runtime, so a host that must not link a transport (Pulse's Tauri hub) can use it.

`rightkit-mesh` re-exports this crate as `rightkit_mesh::devicelink` under its `devicelink` feature and
implements `PathObservation` for its `PathEvent`. (`rightkit-device-link` is a different crate: the
reliable ordered-delivery layer.)

`host` is the circle host role's entry point (`docs/SERVICE-HOSTING.md`, row H-1): `CircleHost`, the
`ServiceHostStatus` every shared resident reports (`host` is `pulse`, `coderight`, another app id or `none`;
`persistent` only on the always-on computer), `RetryBasis` (only a read, an unsent request or an
idempotency-keyed operation is retried, once), and `circle_state_root()`, the one circle state folder per OS
user (`Orthic Labs/DeviceLink/state`) that whichever app holds the circle lock opens. The first app to start
the circle owns it; nothing takes over.
