#![forbid(unsafe_code)]

#[cfg(all(feature = "sqlite", not(target_arch = "wasm32")))]
mod browser_auth;
#[cfg(all(feature = "selfhost", not(target_arch = "wasm32")))]
mod device_tokens;
#[cfg(all(feature = "selfhost", not(target_arch = "wasm32")))]
mod l2_client_http;
#[cfg(all(feature = "selfhost", not(target_arch = "wasm32")))]
mod selfhost_http;
#[cfg(all(feature = "selfhost", not(target_arch = "wasm32")))]
mod v1_http_backend;
