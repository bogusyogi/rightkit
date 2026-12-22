//! The codec of a platform passkey plugin authenticator: the CTAP2 CBOR a plugin API hands over and takes back, the
//! request decoding that decides what the plugin will look at, the response maps, and the key and digest rules for the
//! OS's signature over a request.
//!
//! Pure and bounded: no OS call, no clock, no key, no file, no state. The platform glue (the COM server, the CNG
//! signature call, the plugin API binding, registration) and the ceremony order stay with the app.
//!
//! * [`cbor`]: the bounded CBOR reader and the shortest-form writer.
//! * [`request`]: `authenticatorMakeCredential` and `authenticatorGetAssertion` requests, into typed requests.
//! * [`response`]: the makeCredential and getAssertion responses, and `authenticatorGetInfo`.
//! * [`verify`]: key-blob classification, the SHA-256 request digest and the signature size bound.
//! * [`answer`]: the WebAuthn checks on what the signing service answers: RP ID hash, UP and UV, the attested
//!   credential, the requested credential and the DER signature shape.

pub mod answer;
pub mod cbor;
pub mod request;
pub mod response;
pub mod verify;
