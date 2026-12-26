// Native WhisperKit engine (Track W-C) — runs the 4 precompiled `.mlmodelc`
// stages in-process on the shared CoreML bridge, dropping the `whisperkit-cli`
// subprocess. macOS / ANE only.
//
// The decode loop, mel front end and logits filters are `rightkit-asr`'s; this engine adds the
// crate-free vocabulary, the 30 s windowing and the host's stage timings.
use std::cell::RefCell;
use std::path::Path;
use std::time::Instant;

use objc2::rc::Retained;
use objc2_core_ml::MLMultiArray;
use rightkit_asr::whisper::coreml::greedy::{
    decode_greedy, DecoderBuffers, AUTO_LANG, EOT, LANG_EN,
};
use rightkit_asr::whisper::coreml::{log_mel, MEL_N_MELS};

use crate::coreml::{ml_f16, Stage};

use super::vocab::WhisperVocab;

// 30 s window @ 16 kHz; model fixed shapes.
const WINDOW_SAMPLES: usize = 480_000;

pub struct WhisperCoreMl {
    encoder: Stage,
    decoder: Stage,
    vocab: WhisperVocab,
    /// Decoder input buffers, reused across windows.
    decoder_buffers: RefCell<DecoderBuffers>,
}

impl WhisperCoreMl {
    /// Load the WhisperKit `.mlmodelc` bundle dir + the Whisper tokenizer.
    pub fn load(model_dir: &Path) -> Result<Self, String> {
        // MelSpectrogram.mlmodelc is intentionally NOT loaded — the mel is computed in
        // Rust (canonical whisper log_mel), which beat the WK mel stage on the ANE.
        let encoder = Stage::load(&model_dir.join("AudioEncoder.mlmodelc"))?;
        let mut decoder = Stage::load(&model_dir.join("TextDecoder.mlmodelc"))?;
        let tok_path = model_dir.join("tokenizer.json");
        // DEP-09: a vocab table + GPT-2 byte decoder reproducing `tokenizers`
        // 0.23.2 exactly (parity test in vocab.rs), without the crate.
        let vocab = WhisperVocab::from_file(&tok_path)
            .map_err(|e| format!("load tokenizer {}: {e}", tok_path.display()))?;
        // Logits + both KV updates land in per-stage reusable arrays
        // instead of fresh CoreML allocations every token. Each step reads
        // its outputs fully before the next prediction overwrites them.
        decoder.enable_output_backings();
        tracing::info!(
            target: "rightkit_dictation_inference::whisper_coreml::timing",
            cache_reuse = true,
            "whisper decoder buffer policy"
        );
        Ok(Self {
            encoder,
            decoder,
            vocab,
            decoder_buffers: RefCell::default(),
        })
    }

    /// Look up a Whisper language token id, e.g. `lang_token("ja")` → `<|ja|>`.
    /// `"auto"` returns the AUTO sentinel (-1): Whisper detects the language
    /// itself from the SOT step instead of being forced to one.
    pub fn lang_token(&self, lang: &str) -> i32 {
        if lang == "auto" {
            return AUTO_LANG;
        }
        self.vocab
            .token_to_id(&format!("<|{lang}|>"))
            .map(|x| x as i32)
            .unwrap_or(LANG_EN)
    }

    /// Whether a resolved language token is English.
    pub(crate) fn is_english(lang_tok: i32) -> bool {
        lang_tok == LANG_EN
    }

    fn detok(&self, toks: &[u32]) -> Result<String, String> {
        Ok(self.vocab.decode(toks, true).trim().to_string())
    }

    /// Transcribe 16 kHz mono f32 samples (English, no timestamps). Windows at 30 s.
    pub fn transcribe(&self, audio: &[f32]) -> Result<String, String> {
        self.transcribe_lang_windowed(audio, LANG_EN)
    }

    /// Transcribe 16 kHz mono f32 samples with an explicit Whisper language token.
    ///
    /// Follows the padded-window contract (`docs/ASR_DECODE_CONTRACT.md`) with
    /// Whisper's native 30 s window. This previously advanced by hard
    /// `start += WINDOW_SAMPLES` cuts and joined the pieces with a blind space:
    /// a word straddling a 30 s boundary was split across two decodes with
    /// nothing to repair it. The quiet cut moves each boundary onto a low-energy
    /// span and the shared seam rule de-duplicates overlap.
    pub fn transcribe_lang_windowed(&self, audio: &[f32], lang_tok: i32) -> Result<String, String> {
        self.transcribe_lang_windowed_resolved(audio, lang_tok)
            .map(|(text, _resolved)| text)
    }

    /// Same as `transcribe_lang_windowed`, plus the language token that ended up
    /// active after the last window. For an explicit `lang_tok` this just echoes
    /// it back; for AUTO it is whatever got detected. Callers that decode a
    /// recording across several separate calls (the background static-15
    /// scheduler) use this to lock AUTO onto one language for the whole
    /// recording instead of letting each call detect independently.
    pub fn transcribe_lang_windowed_resolved(
        &self,
        audio: &[f32],
        lang_tok: i32,
    ) -> Result<(String, i32), String> {
        // For AUTO, detect on the first window then lock that language for the
        // rest so the transcript can't flip language mid-dictation.
        let mut active = lang_tok;
        let text = crate::asr::transcribe_padded_window_text(audio, WINDOW_SAMPLES, |seg| {
            let window_started = std::time::Instant::now();
            let enc = self.encode_audio(seg)?;
            let (toks, detected) = self.decode_from_enc(&enc, active)?;
            tracing::info!(
                "whisper window decoded: len_s={:.1} ms={} toks={} lang_tok={}",
                seg.len() as f32 / 16_000.0,
                window_started.elapsed().as_millis(),
                toks.len(),
                detected
            );
            active = detected;
            if toks.is_empty() {
                return Ok(String::new());
            }
            self.detok(&toks)
        })?;
        Ok((text, active))
    }

    /// Single-window transcribe with an explicit language token (clips ≤ 30 s).
    pub fn transcribe_lang(&self, audio: &[f32], lang_tok: i32) -> Result<String, String> {
        let seg = &audio[..audio.len().min(WINDOW_SAMPLES)];
        let enc = self.encode_audio(seg)?;
        let (toks, _) = self.decode_from_enc(&enc, lang_tok)?;
        self.detok(&toks)
    }

    /// CROSS-FEED: decode from an externally-computed log-mel (`128×3000`, C-order),
    /// bypassing the WhisperKit MelSpectrogram stage. Used to prove whether the
    /// WhisperKit-vs-whisper.cpp gap lives in the mel front-end.
    pub fn transcribe_mel_lang(&self, mel: &[f32], lang_tok: i32) -> Result<String, String> {
        if mel.len() != 128 * 3000 {
            return Err(format!("mel must be 128*3000, got {}", mel.len()));
        }
        let mel_arr = ml_f16(&[1, 128, 1, 3000], mel)?;
        let enc: Retained<MLMultiArray> = self.encoder.predict(
            &[("melspectrogram_features", &mel_arr)],
            "encoder_output_embeds",
        )?;
        let (toks, _) = self.decode_from_enc(&enc, lang_tok)?;
        self.detok(&toks)
    }

    /// 16 kHz f32 (≤30 s window) → encoder embeddings via the Rust whisper log-mel.
    fn encode_audio(&self, seg: &[f32]) -> Result<Retained<MLMultiArray>, String> {
        let mel_started = Instant::now();
        let mut padded = vec![0f32; WINDOW_SAMPLES];
        padded[..seg.len()].copy_from_slice(seg);
        let mel = log_mel(&padded).map_err(|e| e.to_string())?; // [128 × 3000] C-order
        let mel_time = mel_started.elapsed();
        let input_started = Instant::now();
        let mel_arr = ml_f16(&[1, MEL_N_MELS, 1, mel.len() / MEL_N_MELS], &mel)?;
        let input_time = input_started.elapsed();
        let encoder_started = Instant::now();
        let encoded = self.encoder.predict(
            &[("melspectrogram_features", &mel_arr)],
            "encoder_output_embeds",
        )?;
        tracing::info!(
            target: "rightkit_dictation_inference::whisper_coreml::timing",
            mel_ms = mel_time.as_secs_f64() * 1000.0,
            mel_input_ms = input_time.as_secs_f64() * 1000.0,
            encoder_ms = encoder_started.elapsed().as_secs_f64() * 1000.0,
            "whisper encoder stages"
        );
        Ok(encoded)
    }

    /// Encoder embeddings → content token ids (greedy KV-cache decode), `lang_tok`
    /// selects the Whisper language in the forced prompt. Pass `AUTO_LANG` (-1) to
    /// let the model detect the language at the SOT step. Returns the decoded
    /// tokens plus the resolved language token (the detected one when AUTO).
    fn decode_from_enc(
        &self,
        enc_arr: &Retained<MLMultiArray>,
        lang_tok: i32,
    ) -> Result<(Vec<u32>, i32), String> {
        // A decode already holding the buffers (re-entry) gets its own.
        let mut busy = DecoderBuffers::default();
        let mut shared = self.decoder_buffers.try_borrow_mut().ok();
        let buffers = shared.as_deref_mut().unwrap_or(&mut busy);
        let decoded = decode_greedy(buffers, enc_arr, lang_tok, |inputs, outputs| {
            self.decoder.predict_multi(inputs, outputs)
        })?;
        if let Some(&(best, _)) = decoded.language_ranking.first() {
            let top: Vec<String> = decoded
                .language_ranking
                .iter()
                .take(5)
                .map(|(t, v)| {
                    format!(
                        "{}={:.2}",
                        self.vocab.id_to_token(*t as u32).unwrap_or_default(),
                        v
                    )
                })
                .collect();
            tracing::info!(
                "whisper auto-detect: picked {} · top5: {}",
                self.vocab.id_to_token(best as u32).unwrap_or_default(),
                top.join("  ")
            );
        }
        let timing = &decoded.timing;
        tracing::info!(
            target: "rightkit_dictation_inference::whisper_coreml::timing",
            decoder_steps = timing.decoder_steps,
            cache_updates = timing.cache_updates,
            reused_inputs = timing.reused_inputs,
            setup_ms = timing.setup.as_secs_f64() * 1000.0,
            decoder_ms = timing.decoder.as_secs_f64() * 1000.0,
            logits_ms = timing.logits.as_secs_f64() * 1000.0,
            cache_copy_ms = timing.cache_copy.as_secs_f64() * 1000.0,
            total_ms = timing.total.as_secs_f64() * 1000.0,
            "whisper decoder stages"
        );
        // keep only sampled text tokens (drop all timestamps and specials)
        let toks = decoded
            .tokens
            .iter()
            .filter(|&&t| t < EOT)
            .map(|&t| t as u32)
            .collect();
        Ok((toks, decoded.language))
    }
}
