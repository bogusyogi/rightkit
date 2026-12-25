//! Native WhisperKit-format Whisper on CoreML (macOS; ANE/GPU/CPU).
//!
//! Runs the precompiled `AudioEncoder.mlmodelc` + `TextDecoder.mlmodelc`
//! in-process. The mel front-end is computed in Rust (canonical openai/whisper
//! log-mel), not by the WhisperKit MelSpectrogram stage.
//!
//! The decode loop itself is [`super::greedy`]; this adds the `tokenizers` vocabulary, language
//! codes and timestamped segments.
use super::bridge::{ml_f16, ComputeUnits, Stage};
use super::greedy::{decode_greedy, DecoderBuffers, AUTO_LANG, EOT, LANG_EN, LANG_LAST, TS_BEGIN};
use super::{log_mel, MEL_N_MELS};
use crate::whisper::{LanguageDetection, Segment, WindowDecoder, WindowOutput, WindowRequest};
use crate::error::{Error, Result};
use objc2::rc::Retained;
use objc2_core_ml::MLMultiArray;
use std::path::Path;
use tokenizers::Tokenizer;

const WINDOW_SAMPLES: usize = crate::whisper::WHISPER_WINDOW_SAMPLES;
const TS_STEP_S: f32 = 0.02;

pub struct WhisperCoreMl {
    encoder: Stage,
    decoder: Stage,
    tokenizer: Tokenizer,
    buffers: DecoderBuffers,
}

impl WhisperCoreMl {
    /// `dir` holds `AudioEncoder.mlmodelc`, `TextDecoder.mlmodelc`, `tokenizer.json`.
    pub fn load(dir: &Path, units: ComputeUnits) -> Result<Self> {
        let m = |e: String| Error::Model(e);
        let encoder = Stage::load(&dir.join("AudioEncoder.mlmodelc"), units).map_err(m)?;
        let decoder = Stage::load(&dir.join("TextDecoder.mlmodelc"), units).map_err(m)?;
        let tok = dir.join("tokenizer.json");
        let tokenizer = Tokenizer::from_file(&tok)
            .map_err(|e| Error::Tokenizer(format!("load {}: {e}", tok.display())))?;
        Ok(Self { encoder, decoder, tokenizer, buffers: DecoderBuffers::default() })
    }

    fn lang_token(&self, code: &str) -> Result<i32> {
        self.tokenizer
            .token_to_id(&format!("<|{code}|>"))
            .filter(|id| (LANG_EN as u32..=LANG_LAST as u32).contains(id))
            .map(|id| id as i32)
            .ok_or_else(|| Error::Config(format!("unknown Whisper language code `{code}`")))
    }

    fn detok(&self, toks: &[u32]) -> Result<String> {
        self.tokenizer
            .decode(toks, true)
            .map(|s| s.trim().to_string())
            .map_err(|e| Error::Tokenizer(format!("detokenize: {e}")))
    }

    fn encode_audio(&self, seg: &[f32]) -> Result<Retained<MLMultiArray>> {
        let mut padded = vec![0f32; WINDOW_SAMPLES];
        padded[..seg.len()].copy_from_slice(seg);
        let mel = log_mel(&padded)?; // [128 x 3000] C-order
        let arr = ml_f16(&[1, MEL_N_MELS, 1, mel.len() / MEL_N_MELS], &mel).map_err(Error::Model)?;
        let mut outs = self
            .encoder
            .predict_multi(&[("melspectrogram_features", &arr)], &["encoder_output_embeds"])
            .map_err(Error::Model)?;
        Ok(outs.remove(0))
    }

    /// Greedy KV-cache decode. Returns sampled ids (text and timestamp tokens,
    /// EOT excluded) and the resolved language token.
    fn decode_tokens(&mut self, enc: &Retained<MLMultiArray>, lang_tok: i32) -> Result<(Vec<i32>, i32)> {
        let decoder = &self.decoder;
        let decoded = decode_greedy(&mut self.buffers, enc, lang_tok, |inputs, outputs| {
            decoder.predict_multi(inputs, outputs)
        })
        .map_err(Error::Model)?;
        Ok((decoded.tokens, decoded.language))
    }

    /// Split sampled tokens at timestamp tokens into segments.
    fn segments(&self, toks: &[i32], window_s: f32) -> Result<Vec<Segment>> {
        let mut out = Vec::new();
        let (mut start, mut buf): (f32, Vec<u32>) = (0.0, Vec::new());
        for &t in toks {
            if t >= TS_BEGIN {
                let ts = ((t - TS_BEGIN) as f32 * TS_STEP_S).min(window_s);
                if !buf.is_empty() {
                    let text = self.detok(&buf)?;
                    if !text.is_empty() {
                        out.push(seg_from_secs(text, start, ts));
                    }
                    buf.clear();
                }
                start = ts;
            } else if t < EOT {
                buf.push(t as u32);
            }
        }
        if !buf.is_empty() {
            let text = self.detok(&buf)?;
            if !text.is_empty() {
                out.push(seg_from_secs(text, start, window_s));
            }
        }
        Ok(out)
    }
}

/// CoreML segments carry seconds only (the decoder emits timestamp tokens, not
/// frame indices), so sample positions are derived by rounding seconds at 16 kHz.
/// This is the one float round-trip in the Whisper output; whisper.cpp output
/// is exact centiseconds and does not take this path.
fn seg_from_secs(text: String, start: f32, end: f32) -> Segment {
    let to_samples = |s: f32| (s.max(0.0) as f64 * 16_000.0).round() as u64;
    Segment {
        raw_text: text.clone(),
        text,
        start,
        end,
        start_sample: to_samples(start),
        end_sample: to_samples(end).max(to_samples(start)),
    }
}

impl WindowDecoder for WhisperCoreMl {
    fn detect_window(&mut self, _samples: &[f32]) -> Result<LanguageDetection> {
        Err(Error::Config(
            "language detection without decoding is implemented for the whisper.cpp backend only".into(),
        ))
    }

    fn decode_window(&mut self, samples: &[f32], req: &WindowRequest<'_>) -> Result<WindowOutput> {
        if !req.timed || req.token_timestamps || req.max_len > 0 || req.split_on_word {
            return Err(Error::Config(
                "text-only decode, token timestamps, max_len and split_on_word are whisper.cpp options".into(),
            ));
        }
        let lang = req.lang;
        let lang_tok = match lang {
            Some(code) => self.lang_token(code)?,
            None => AUTO_LANG,
        };
        let enc = self.encode_audio(samples)?;
        let (toks, resolved) = self.decode_tokens(&enc, lang_tok)?;
        let code = if resolved == AUTO_LANG {
            "en".to_string()
        } else {
            self.tokenizer
                .id_to_token(resolved as u32)
                .map(|t| t.trim_start_matches("<|").trim_end_matches("|>").to_string())
                .unwrap_or_else(|| "en".into())
        };
        Ok(WindowOutput {
            segments: self.segments(&toks, samples.len() as f32 / 16_000.0)?,
            words: Vec::new(),
            language: code,
        })
    }
}
