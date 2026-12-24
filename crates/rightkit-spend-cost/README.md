# rightkit-spend-cost

The cost model over `rightkit-spend`: versioned price rows and their qualification, allowance
currency, per-route safety factors and ceilings, variance flags, dispatch actuals, and the reserve,
commit and release flow in one ledger transaction each.

Moved into RightKit from PostRight (postright-engine `spend.rs`) on 2026-12-24.

The app supplies:

- `CostStore`: its own tables, on the ledger's connection. The app keeps their schema and SQL.
- `Host`: the clock, the instant text form and `authorize`, asked before every price, allowance,
  safety-factor and acknowledgement write. There is no default that allows.

`Host::now` must be the app's clock, never a value from a request. A request's `claimed_now` can
only refuse more.

Limits: an estimate is checked for zero, not against the ceiling; actuals are the caller's
declaration; `month` and `older_than_secs` are the caller's.
