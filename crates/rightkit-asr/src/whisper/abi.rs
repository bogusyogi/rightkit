//! The structs of whisper.cpp v1.9.3 that cross the library boundary by value, declared once.
//!
//! Their layouts were verified field by field against `include/whisper.h` of that tag; a mismatch
//! corrupts fields silently, so a binding refuses any library whose `whisper_version()` is not
//! [`PINNED_WHISPER_VERSION`]. To upgrade: rebuild from the new tag, re-diff this file against its
//! `whisper.h`, then bump the pin.

use std::ffi::{c_char, c_float, c_int, c_void};

pub const PINNED_WHISPER_VERSION: &str = "1.9.3";

/// `enum whisper_sampling_strategy`.
pub type Strategy = c_int;

/// `whisper_aheads` (include/whisper.h:111-114).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Aheads {
    pub n_heads: usize,
    pub heads: *const c_void,
}

/// `whisper_context_params` (include/whisper.h:116-129). Take it from the library's own
/// `whisper_context_default_params()` and override from there.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct ContextParams {
    pub use_gpu: bool,
    pub flash_attn: bool,
    /// Index among ggml backend devices of type GPU or IGPU, in ggml registry order, not a DXGI
    /// adapter index.
    pub gpu_device: c_int,
    pub dtw_token_timestamps: bool,
    pub dtw_aheads_preset: c_int,
    pub dtw_n_top: c_int,
    pub dtw_aheads: Aheads,
    pub dtw_mem_size: usize,
}

/// `whisper_full_params`. `bool` is one byte, `enum` a 4-byte `c_int`.
#[repr(C)]
pub struct FullParams {
    pub strategy: Strategy,
    pub n_threads: c_int,
    pub n_max_text_ctx: c_int,
    pub offset_ms: c_int,
    pub duration_ms: c_int,
    pub translate: bool,
    pub no_context: bool,
    pub no_timestamps: bool,
    pub single_segment: bool,
    pub print_special: bool,
    pub print_progress: bool,
    pub print_realtime: bool,
    pub print_timestamps: bool,
    pub token_timestamps: bool,
    pub thold_pt: c_float,
    pub thold_ptsum: c_float,
    pub max_len: c_int,
    pub split_on_word: bool,
    pub max_tokens: c_int,
    pub debug_mode: bool,
    pub audio_ctx: c_int,
    pub tdrz_enable: bool,
    pub suppress_regex: *const c_char,
    pub initial_prompt: *const c_char,
    pub carry_initial_prompt: bool,
    pub prompt_tokens: *const c_int,
    pub prompt_n_tokens: c_int,
    pub language: *const c_char,
    pub detect_language: bool,
    pub suppress_blank: bool,
    pub suppress_nst: bool,
    pub temperature: c_float,
    pub max_initial_ts: c_float,
    pub length_penalty: c_float,
    pub temperature_inc: c_float,
    pub entropy_thold: c_float,
    pub logprob_thold: c_float,
    pub no_speech_thold: c_float,
    pub greedy_best_of: c_int,
    pub beam_search_beam_size: c_int,
    pub beam_search_patience: c_float,
    pub new_segment_callback: *const c_void,
    pub new_segment_callback_user_data: *mut c_void,
    pub progress_callback: *const c_void,
    pub progress_callback_user_data: *mut c_void,
    pub encoder_begin_callback: *const c_void,
    pub encoder_begin_callback_user_data: *mut c_void,
    pub abort_callback: Option<extern "C" fn(*mut c_void) -> bool>,
    pub abort_callback_user_data: *mut c_void,
    pub logits_filter_callback: *const c_void,
    pub logits_filter_callback_user_data: *mut c_void,
    pub grammar_rules: *const *const c_void,
    pub n_grammar_rules: usize,
    pub i_start_rule: usize,
    pub grammar_penalty: c_float,
    pub vad: bool,
    pub vad_model_path: *const c_char,
    pub vad_params: VadParams,
}

#[repr(C)]
pub struct VadParams {
    pub threshold: c_float,
    pub min_speech_duration_ms: c_int,
    pub min_silence_duration_ms: c_int,
    pub max_speech_duration_s: c_float,
    pub speech_pad_ms: c_int,
    pub samples_overlap: c_float,
}

/// Compile-time ABI pins: offsets measured from the v1.9.3 header under the
/// MSVC x64 ABI (see the module documentation). A failed assert here means this file no
/// longer mirrors the C structs and must be re-diffed before shipping.
#[cfg(target_pointer_width = "64")]
const _: () = {
    use std::mem::{offset_of, size_of};
    assert!(size_of::<ContextParams>() == 48);
    assert!(offset_of!(ContextParams, flash_attn) == 1);
    assert!(offset_of!(ContextParams, gpu_device) == 4);
    assert!(offset_of!(ContextParams, dtw_token_timestamps) == 8);
    assert!(offset_of!(ContextParams, dtw_aheads_preset) == 12);
    assert!(offset_of!(ContextParams, dtw_n_top) == 16);
    assert!(offset_of!(ContextParams, dtw_aheads) == 24);
    assert!(offset_of!(ContextParams, dtw_mem_size) == 40);
    assert!(size_of::<VadParams>() == 24);
    assert!(size_of::<FullParams>() == 304);
    assert!(offset_of!(FullParams, n_threads) == 4);
    assert!(offset_of!(FullParams, translate) == 20);
    assert!(offset_of!(FullParams, print_timestamps) == 27);
    assert!(offset_of!(FullParams, token_timestamps) == 28);
    assert!(offset_of!(FullParams, thold_pt) == 32);
    assert!(offset_of!(FullParams, max_len) == 40);
    assert!(offset_of!(FullParams, split_on_word) == 44);
    assert!(offset_of!(FullParams, max_tokens) == 48);
    assert!(offset_of!(FullParams, debug_mode) == 52);
    assert!(offset_of!(FullParams, audio_ctx) == 56);
    assert!(offset_of!(FullParams, tdrz_enable) == 60);
    assert!(offset_of!(FullParams, suppress_regex) == 64);
    assert!(offset_of!(FullParams, initial_prompt) == 72);
    assert!(offset_of!(FullParams, carry_initial_prompt) == 80);
    assert!(offset_of!(FullParams, prompt_tokens) == 88);
    assert!(offset_of!(FullParams, prompt_n_tokens) == 96);
    assert!(offset_of!(FullParams, language) == 104);
    assert!(offset_of!(FullParams, detect_language) == 112);
    assert!(offset_of!(FullParams, suppress_nst) == 114);
    assert!(offset_of!(FullParams, temperature) == 116);
    assert!(offset_of!(FullParams, no_speech_thold) == 140);
    assert!(offset_of!(FullParams, greedy_best_of) == 144);
    assert!(offset_of!(FullParams, beam_search_beam_size) == 148);
    assert!(offset_of!(FullParams, beam_search_patience) == 152);
    assert!(offset_of!(FullParams, new_segment_callback) == 160);
    assert!(offset_of!(FullParams, abort_callback) == 208);
    assert!(offset_of!(FullParams, abort_callback_user_data) == 216);
    assert!(offset_of!(FullParams, logits_filter_callback_user_data) == 232);
    assert!(offset_of!(FullParams, grammar_rules) == 240);
    assert!(offset_of!(FullParams, i_start_rule) == 256);
    assert!(offset_of!(FullParams, grammar_penalty) == 264);
    assert!(offset_of!(FullParams, vad) == 268);
    assert!(offset_of!(FullParams, vad_model_path) == 272);
    assert!(offset_of!(FullParams, vad_params) == 280);
};
