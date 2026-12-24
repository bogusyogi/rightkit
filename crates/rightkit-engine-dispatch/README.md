# rightkit-engine-dispatch

Dispatch of an outgoing content brief to an editor engine that runs as an external process: `dispatch.run`, `dispatch.list`
and `dispatch.sweep`. The engine's identity is recorded on each attempt and a dead attempt's engine is swept only when it is
provably the recorded process. The brief store, the contract check, the text gate, the envelope acceptance, the attempt
table and its migrations stay with the host, behind the `DispatchHost` and `AttemptStore` ports.

Moved from PostRight's engine `dispatch.rs` (24 Dec 2026). The engine ids, app names and product copy are parameters
(`EngineDef`), not literals in this crate.
