//! What the client promises a host, checked without a Membrane: how the `membrane` CLI is read,
//! the push secret check, and the tier and row as they cross to the engine.

#[path = "contract/membrane_cli.rs"]
mod membrane_cli;
#[path = "contract/secret_check.rs"]
mod secret_check;
#[path = "contract/tier_wire.rs"]
mod tier_wire;
