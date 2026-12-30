//! Chat between computers that have no direct way, and the cloud sessions in it.
//!
//! A message is sealed to the receiver's key and signed by the sender, and a mailbox keeps it until the receiver
//! confirms it has stored it. The mailbox sees ids, sizes and times, never the text.
//!
//! * [`protocol`]: what travels, what is signed, and the limits. The Worker needs only this.
//! * [`seal`] (feature `client`): HPKE to the receiver's X-Wing key, with sender, receiver and id bound in.
//! * [`client`] (feature `client`): the connection, the receipts and the reconnecting.
//! * [`circle`] (feature `circle`): a computer's identity and trust from the owner's signed device list.

pub mod protocol;

#[cfg(feature = "circle")]
pub mod circle;
#[cfg(feature = "client")]
pub mod client;
#[cfg(feature = "client")]
mod connect;
#[cfg(feature = "client")]
pub mod seal;

pub use rightkit_circle_key as circle_key;
