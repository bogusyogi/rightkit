# Changelog

## 0.1.0 (unreleased)

- New crate, moved from PostRight's engine `dispatch.rs` and `protocol/dispatch.rs`. Behaviour kept: the attempt outcomes, error codes, the leftover sweep actions, the envelope checks and the `dispatch.*` method names.
- Ports: `DispatchHost` (brief load, scope check, contract check, text gate, envelope acceptance, engine location, scratch root) and `AttemptStore` (read handle and write transaction over the attempt rows). No SQL and no migrations live here.
- Fixed: a `now` far in the future on `dispatch.sweep` or `dispatch.run` judged another process's live attempt stale, stopped its engine and settled it `interrupted`. Age is now measured by the earlier of `now` and the wall clock. Not compiled.
- Fixed: a brief delivered between the first check and the attempt write no longer leads to a second engine run. The delivered check is repeated under the attempt write lock before any attempt row is written.
- Shapes: `DispatchRunOutput.delivery` and `deliveries` carry the host's delivery records as JSON values.
