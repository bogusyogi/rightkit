//! Speech adapter: transcription runs only through HeardRight (`orthic-speech`); there is no
//! in-process engine and no local speech model.
use std::path::Path;
use std::sync::atomic::AtomicBool;

pub use crate::speech::AsrOutput;

/// Transcribe a 16 kHz mono WAV through HeardRight. With no speech service the error is
/// `crate::speech::HEARDRIGHT_REQUIRED`. A test process gets the isolated suite root injected, so
/// it never reaches the real per-user suite folder or a real HeardRight; an installed run uses the
/// machine-wide suite root.
pub fn transcribe(
    wav: &Path,
    cancel: &AtomicBool,
    progress: &dyn Fn(u8, &str),
) -> Result<AsrOutput, String> {
    match rightkit_ingest_protocol::suite_root_override() {
        Some(root) => crate::speech::transcribe_at(&root, wav, cancel, progress),
        None => crate::speech::transcribe(wav, cancel, progress),
    }
}
