//! One binary for the integration tests; `kill` stays separate because its switch is process-global.
mod control_plane;
mod delivery_unconfirmed;
mod durable_lease;
mod editor_readback;
