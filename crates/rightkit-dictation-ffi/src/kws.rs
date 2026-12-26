//! C surface for streaming keyword spotting under the `rightkit_dictation_kws_*` names. Each one
//! forwards to `rightkit_asr::kws_ffi`, which holds the only implementation; the ONNX Runtime
//! binding is shared with it. Every spotter carries the shipped Sherpa configuration, which adds a
//! 38-frame active-path expiry to that module's settings. Strings returned here are released with
//! `rightkit_dictation_string_free`.

use std::ffi::c_char;

use rightkit_asr::kws_ffi as asr;

/// Model files inside the KWS payload directory (the Sherpa payload names).
pub use rightkit_asr::kws_ffi::{DECODER_FILE, ENCODER_FILE, JOINER_FILE, TOKENS_FILE};

/// Active-path expiry: 1.52 s of 40 ms frames.
const ACTIVE_PATH_TTL_FRAMES: i32 = 38;

/// Opaque spotter handle: the three model sessions and the keyword graph.
pub type RightKitKwsSpotter = asr::RightKitAsrKwsSpotter;

/// Opaque stream handle: one audio stream's features, encoder cache and beam.
pub type RightKitKwsStream = asr::RightKitAsrKwsStream;

/// Bind ONNX Runtime for every spotter in this process. NULL asks for the process
/// default: the runtime already bound here, else the one statically linked into the
/// process (iOS only). Otherwise pass the absolute path of an ONNX Runtime shared
/// library; repeating it succeeds without rebinding, and a different library fails
/// because a loaded runtime cannot be replaced.
///
/// Returns 0 on success. On failure returns -1 and, when `error_out` is not null,
/// stores a message released with `rightkit_dictation_string_free`.
///
/// # Safety
///
/// `ort_library_path` must be null or a valid NUL-terminated C string, and
/// `error_out` must be null or point to a writable `char *`, both valid for the call.
#[no_mangle]
pub unsafe extern "C" fn rightkit_dictation_kws_runtime_init(
    ort_library_path: *const c_char,
    error_out: *mut *mut c_char,
) -> i32 {
    unsafe { asr::rightkit_asr_kws_runtime_init(ort_library_path, error_out) }
}

/// Create a spotter over `model_dir` (encoder, decoder, joiner and `tokens.txt` with
/// the payload's file names) and the keyword list `keywords_file` (relative to
/// `model_dir` unless absolute). `keywords_threshold` applies to keyword lines with
/// no `#threshold`; `max_active_paths` is the beam width.
///
/// Returns null on failure and, when `error_out` is not null, stores a message
/// released with `rightkit_dictation_string_free`. Release the spotter with
/// `rightkit_dictation_kws_spotter_destroy`.
///
/// # Safety
///
/// `model_dir` and `keywords_file` must be null or valid NUL-terminated C strings,
/// and `error_out` must be null or point to a writable `char *`, all valid for the call.
#[no_mangle]
pub unsafe extern "C" fn rightkit_dictation_kws_spotter_create(
    model_dir: *const c_char,
    keywords_file: *const c_char,
    keywords_threshold: f32,
    max_active_paths: i32,
    error_out: *mut *mut c_char,
) -> *mut RightKitKwsSpotter {
    unsafe {
        asr::rightkit_asr_kws_spotter_create(
            model_dir,
            keywords_file,
            keywords_threshold,
            max_active_paths,
            ACTIVE_PATH_TTL_FRAMES,
            error_out,
        )
    }
}

/// Release a spotter. Null is ignored.
///
/// # Safety
///
/// `spotter` must be null or a pointer returned by `rightkit_dictation_kws_spotter_create`
/// that is not used again and not released twice.
#[no_mangle]
pub unsafe extern "C" fn rightkit_dictation_kws_spotter_destroy(spotter: *mut RightKitKwsSpotter) {
    unsafe { asr::rightkit_asr_kws_spotter_destroy(spotter) }
}

/// Create a fresh stream for `spotter` (Sherpa `CreateKeywordStream`). Returns null
/// on failure. Release it with `rightkit_dictation_kws_stream_destroy`.
///
/// # Safety
///
/// `spotter` must be null or a live pointer from `rightkit_dictation_kws_spotter_create`.
#[no_mangle]
pub unsafe extern "C" fn rightkit_dictation_kws_stream_create(
    spotter: *mut RightKitKwsSpotter,
) -> *mut RightKitKwsStream {
    unsafe { asr::rightkit_asr_kws_stream_create(spotter) }
}

/// Release a stream. Null is ignored.
///
/// # Safety
///
/// `stream` must be null or a pointer returned by `rightkit_dictation_kws_stream_create`
/// that is not used again and not released twice.
#[no_mangle]
pub unsafe extern "C" fn rightkit_dictation_kws_stream_destroy(stream: *mut RightKitKwsStream) {
    unsafe { asr::rightkit_asr_kws_stream_destroy(stream) }
}

/// Append `count` mono 16 kHz samples in `[-1, 1]` (Sherpa `AcceptWaveform` at
/// 16 kHz). Zero samples is a no-op. Returns 0 on success, -1 on failure.
///
/// # Safety
///
/// `stream` must be null or a live stream pointer, and `samples` must be null (only
/// with `count == 0`) or point to `count` readable `f32` values.
#[no_mangle]
pub unsafe extern "C" fn rightkit_dictation_kws_stream_accept(
    stream: *mut RightKitKwsStream,
    samples: *const f32,
    count: i32,
) -> i32 {
    unsafe { asr::rightkit_asr_kws_stream_accept(stream, samples, count) }
}

/// 1 when `stream` holds a full encoder chunk beyond what was decoded, 0 when not,
/// -1 on failure (Sherpa `IsKeywordStreamReady`).
///
/// # Safety
///
/// `spotter` and `stream` must each be null or a live pointer from this library.
#[no_mangle]
pub unsafe extern "C" fn rightkit_dictation_kws_stream_is_ready(
    spotter: *mut RightKitKwsSpotter,
    stream: *mut RightKitKwsStream,
) -> i32 {
    unsafe { asr::rightkit_asr_kws_stream_is_ready(spotter, stream) }
}

/// Decode one encoder chunk (Sherpa `DecodeKeywordStream`). Call while
/// `rightkit_dictation_kws_stream_is_ready` returns 1. Returns 0 on success, -1 on
/// failure, including a stream created by another spotter.
///
/// # Safety
///
/// `spotter` and `stream` must each be null or a live pointer from this library.
#[no_mangle]
pub unsafe extern "C" fn rightkit_dictation_kws_stream_decode(
    spotter: *mut RightKitKwsSpotter,
    stream: *mut RightKitKwsStream,
) -> i32 {
    unsafe { asr::rightkit_asr_kws_stream_decode(spotter, stream) }
}

/// The oldest unreported detection as Sherpa `GetKeywordResultAsJson` reports it:
/// `{"keyword": "...", "timestamps": [0.28, ...], "tokens": [...]}` with timestamps
/// in seconds printed to two decimals. A detection is reported once: call until
/// `keyword` is empty to read them all. Returns null on failure;
/// release the string with `rightkit_dictation_string_free`.
///
/// # Safety
///
/// `spotter` and `stream` must each be null or a live pointer from this library.
#[no_mangle]
pub unsafe extern "C" fn rightkit_dictation_kws_stream_result_json(
    spotter: *mut RightKitKwsSpotter,
    stream: *mut RightKitKwsStream,
) -> *mut c_char {
    unsafe { asr::rightkit_asr_kws_stream_result_json(spotter, stream) }
}

/// Clear the stream's beam and encoder cache (Sherpa `ResetKeywordStream`); buffered
/// features stay and timestamps restart from zero. Returns 0 on success, -1 on failure.
///
/// # Safety
///
/// `spotter` and `stream` must each be null or a live pointer from this library.
#[no_mangle]
pub unsafe extern "C" fn rightkit_dictation_kws_stream_reset(
    spotter: *mut RightKitKwsSpotter,
    stream: *mut RightKitKwsStream,
) -> i32 {
    unsafe { asr::rightkit_asr_kws_stream_reset(spotter, stream) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rightkit_dictation_string_free;
    use std::ffi::{CStr, CString};
    use std::ptr::null_mut;

    fn take_string(value: *mut c_char) -> Option<String> {
        if value.is_null() {
            return None;
        }
        let text = unsafe { CStr::from_ptr(value) }
            .to_str()
            .unwrap()
            .to_owned();
        unsafe { rightkit_dictation_string_free(value) };
        Some(text)
    }

    #[test]
    fn entry_points_fail_closed_on_null_arguments() {
        let mut error: *mut c_char = null_mut();
        let keywords = CString::new("keywords.txt").unwrap();
        let spotter = unsafe {
            rightkit_dictation_kws_spotter_create(
                null_mut(),
                keywords.as_ptr(),
                0.25,
                8,
                &mut error,
            )
        };
        assert!(spotter.is_null());
        assert_eq!(take_string(error).as_deref(), Some("model_dir is null"));

        let spotter = null_mut();
        let stream = null_mut();
        let sample = 0.0f32;
        unsafe {
            assert!(rightkit_dictation_kws_stream_create(spotter).is_null());
            assert_eq!(rightkit_dictation_kws_stream_accept(stream, &sample, 1), -1);
            assert_eq!(rightkit_dictation_kws_stream_is_ready(spotter, stream), -1);
            assert_eq!(rightkit_dictation_kws_stream_decode(spotter, stream), -1);
            assert!(rightkit_dictation_kws_stream_result_json(spotter, stream).is_null());
            assert_eq!(rightkit_dictation_kws_stream_reset(spotter, stream), -1);
            rightkit_dictation_kws_stream_destroy(stream);
            rightkit_dictation_kws_spotter_destroy(spotter);
        }
    }

    #[cfg(not(target_os = "ios"))]
    #[test]
    fn runtime_init_without_a_library_path_fails_off_ios() {
        let mut error: *mut c_char = null_mut();
        assert_eq!(
            unsafe { rightkit_dictation_kws_runtime_init(std::ptr::null(), &mut error) },
            -1
        );
        assert!(take_string(error).is_some());
    }
}
