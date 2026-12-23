//! Push-to-talk dictation: records the microphone with `rightkit-audio`, hands the finished WAV to
//! the running shared speech host and returns the text. It never launches a host.

pub mod capture;
pub mod code;
pub mod events;
pub mod host;
pub mod recording;
pub mod session;
pub mod settings;

pub use capture::CpalRecorder;
pub use code::{VoiceCode, VoiceFailure};
pub use events::{VoiceEvent, VoiceEvents};
pub use host::{availability_here, os_has_speech_host, suite_root, Availability};
pub use recording::RecordingFolder;
pub use session::{Captured, Dictation, Phase, Recorder};
