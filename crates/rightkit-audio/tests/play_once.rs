#![cfg(feature = "playback")]

use std::path::Path;

use rightkit_audio::playback::play_once;
use rightkit_audio::AudioError;

// Audible playback needs an output device; a file that cannot be decoded fails before one is opened.
#[test]
fn a_missing_file_is_a_wav_error() {
    let result = play_once(Path::new("no-such-directory/chime.wav"));
    assert!(matches!(result, Err(AudioError::Wav(_))), "{result:?}");
}
