//! `rightkit-content-proof`: store-free pieces of claim and proof review for published content.
//!
//! - [`numbers`]: exact decimal reading and tokenization of the numbers a claim states.
//! - [`claims`]: which numbers in a text need a claim, and when a claim's span states one.
//!
//! The proof store, approval policy and review records belong to the host app.

pub mod claims;
pub mod numbers;
