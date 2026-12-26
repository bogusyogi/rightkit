//! `rightkit-research-digest`: dated research findings turned into draft calendar entries.
//!
//! - [`Digests::put`] stores a digest once; [`Digests::get`] and [`Digests::list`] read them.
//! - [`Digests::plan`] lists what [`Digests::apply`] would add: one draft per entry not yet applied, entries
//!   taking the free posting slots in order. A slot is free when its UTC instant is not the instant of a
//!   calendar entry in scope and not reserved by an earlier application.
//! - [`Digests::apply`] creates, per planned item, the brief (`brief.put`) and the draft calendar entry
//!   (`calendar.put`, with a placeholder caption that `calendar.approve` refuses), then records the
//!   application and its slot reservation in one host transaction.
//! - [`Digests::applied`], [`Digests::release`] and [`Digests::reserved`] read and free applications and slots.
//!
//! The calendar calls go through `rightkit-content-plan`'s [`calendar`](rightkit_content_plan::calendar)
//! functions over the host's [`CalendarStore`](rightkit_content_plan::calendar::CalendarStore), which the
//! host's [`DigestStore`] extends. This crate fetches nothing and reads no clock: `now` is an input.
//!
//! The host supplies the digest, application and reservation tables through [`DigestStore`], and the copy
//! (the label and the brief type) through [`DigestConfig`]. Ids derived from the digest and entry ids are
//! stored, so their form is fixed here.
//!
//! Module layout: [`protocol`] (payload shapes), [`port`] (the host trait), [`digest`] (the rules).

pub mod digest;
pub mod port;
pub mod protocol;

pub use digest::{DigestConfig, Digests};
pub use port::DigestStore;
pub use rightkit_social_publish::Fail;
