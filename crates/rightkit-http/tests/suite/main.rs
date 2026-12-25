//! Integration tests that share the test servers, in one test binary. None of them depends on
//! process state (environment, current executable, process-wide statics); the two that set
//! proxy variables are separate binaries.

#[path = "../common/policy.rs"]
mod policy;
#[path = "../common/proxy.rs"]
mod proxy;
#[path = "../common/raw.rs"]
mod raw;
#[path = "../common/refused.rs"]
mod refused;
mod testing;

mod address_policy;
mod async_audit;
mod async_e2e;
mod async_policy;
mod attempt_hook;
mod attempt_outcomes;
mod audit_030;
mod audit_030_async;
mod audit_fixes;
mod bodiless_framing;
mod borrowed_cancel;
mod credential_scope;
mod e2e;
mod idle_cancel;
mod phases;
mod proxy_modes;
mod redirect_guard;
mod request_policy;
mod second_read;
mod second_read_async;
mod send_headers;
mod third_read;
mod trust_https;
mod url_entry;
