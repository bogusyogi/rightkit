//! Media evidence of `rightkit-qa` (audio, loudness, frames, microphone play) and the loopback-scoped browser driver.
//! Apps depend on `rightkit-qa`, which re-exports every module here.

// Modules of the lower crates, under the `crate::` paths the code here names them by.
use rightkit_qa_core::{config, process, settings, util};

pub mod audio;
#[cfg(feature = "browser")]
pub mod browser;
pub mod loudness;
pub mod media;
/// Play an owner's recording as an app's microphone input through a virtual loopback device.
pub mod mic;
