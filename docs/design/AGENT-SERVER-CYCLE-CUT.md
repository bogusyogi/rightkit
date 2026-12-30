# rightkit-agent-server: cutting the module cycle (stage 2)

Status: proposal, nothing below is built.

## Measured
At `origin/main` `1ab7fc1482`, 96 top-level modules of `rightkit-agent-server`
(176,335 lines) form one dependency cycle by `crate::` references (test code
included), centred on `api`, `main_runtime`, `api_permissions` and
`api_stores`. Crates cannot cycle, so no crate boundary can run through it, and
the crate stays far over the 20,000-line cap.

## Seam to cut
1. State at the bottom: move `DaemonState`, its store traits and the helpers
   every router takes from `api` (`lock_recover`, `now_iso`) into a state
   crate that names no router, CLI or TUI module.
2. Invert upward calls: where state or a lower module calls `main_runtime`,
   `api_permissions` or a router, declare a trait in the state crate and let
   the server install the implementation at start-up.
3. Routers become leaves: each exports `Router<DaemonState>`; only the server
   composes them.
4. Inherent `impl DaemonState` blocks must move with the type, or become
   extension traits in the crate that needs them.

## Order
State crate first, then one router group per PR, then CLI and TUI. After each
step, recount the cycle before choosing the next cut. At least 11 crates are
needed: 212,000 lines at under 19,800 each.
