//! Integration tests that share the mock server, in one test binary. None of them depends on
//! process state (environment, current executable, process-wide statics).

#[path = "../../src/testing.rs"]
mod testing;

mod durable_keychain;
mod durable_pending;
mod e2e;
mod loopback_gateway;
mod presets;
mod server;
mod signin;
mod token_params;
