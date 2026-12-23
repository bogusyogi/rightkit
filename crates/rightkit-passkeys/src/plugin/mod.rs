//! The codec of a platform passkey plugin authenticator: the CTAP2 CBOR a plugin API hands over and takes back, the
//! request decoding that decides what the plugin will look at, the response maps, and the key and digest rules for the
//! OS's signature over a request.
//!
//! The codec and the ceremonies are pure and bounded: no OS call, no clock, no key, no file, no state. The plugin
//! host is here too, because it is the same for every app: what it decides ([`host`]), its connection to the signing
//! service (`daemon`) and the Windows glue (`win`: the COM server, the CNG signature call, the plugin API binding,
//! the verification prompt, registration). The app supplies its class id, names, method names and wording.
//!
//! * [`cbor`]: the bounded CBOR reader and the shortest-form writer.
//! * [`request`]: `authenticatorMakeCredential` and `authenticatorGetAssertion` requests, into typed requests.
//! * [`response`]: the makeCredential and getAssertion responses, and `authenticatorGetInfo`.
//! * [`verify`]: key-blob classification, the SHA-256 request digest and the signature size bound.
//! * [`answer`]: the WebAuthn checks on what the signing service answers: RP ID hash, UP and UV, the attested
//!   credential, the requested credential and the DER signature shape.
//! * [`engine`]: the [`engine::Engine`] seam, the method names the app supplies ([`engine::Methods`]), the wire
//!   parameters and the strict parsing of the service's answers.
//! * [`ceremony`]: the two ceremonies in their order, the in-flight registry and replay guard, the cancel token, the
//!   refusals and their HRESULTs, and the verification verdict.
//! * [`host`]: the idle exit, the bounds on OS buffers, the trust in the OS signing key, the order of a user
//!   verification and the registration results.
//! * `daemon`: the [`engine::Engine`] over a verified daemon connection, desktop only.

pub mod answer;
pub mod cbor;
pub mod ceremony;
#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
pub mod daemon;
pub mod engine;
pub mod host;
pub mod request;
pub mod response;
pub mod verify;
#[cfg(windows)]
pub mod win;
