//! Engine command handlers (feature `engine-commands`): `shorts.propose`, `shorts.accept`,
//! `moments.ocr_index` and `moments.search`; [`batch`] is the renders and QA of a durable batch.

pub mod batch;
pub mod batch_evidence;
pub mod moments;
pub mod shorts;
