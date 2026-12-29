//! One program for the tests that change nothing shared by their process, so the crate links once for them all.
mod adoption;
mod embedding_gemma2_bundles;
mod embedding_gemma2_e43;
mod embedding_gemma_spec;
mod entitlement_typed;
mod http_options;
mod install;
mod keep_and_lease;
mod lease_bounded;
mod lease_unbounded;
mod mirrors_flat_hook;
mod parakeet_ultra;
mod seed_from_dir;
mod suite;
mod vetted_http;
