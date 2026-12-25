//! The greedy KV-cache decode of a WhisperKit `TextDecoder.mlmodelc`, apart from how the model is
//! loaded and called: every CoreML Whisper engine in the workspace runs this one loop.
//!
//! A port of WhisperKit's `TextDecoder.decodeText`. Per step: force the prompt token while inside
//! the prompt, else feed the previously sampled token; predict; apply the logits filters; argmax;
//! write the `[1,5120,1,1]` KV update into `cache[:,:,:,i]`; advance the two masks. The
//! TextDecoderContextPrefill stage is not used.

use super::bridge::{f16_set, i32_set, ml_f16, ml_i32, read_f16};
use super::logits::{apply_filters, argmax};
use half::f16;
use objc2::rc::Retained;
use objc2_core_ml::MLMultiArray;
use std::time::{Duration, Instant};

const KV_DIM: usize = 5120; // 1280 d_model x 4 turbo decoder layers
const KV_MAX: usize = 448; // max decoded positions (key_cache seq dim)
pub const VOCAB: usize = 51866;

// Special token ids (Whisper large-v3, from generation_config.json).
pub const SOT: i32 = 50258; // <|startoftranscript|>
pub const EOT: i32 = 50257; // <|endoftext|>  (also pad)
pub const LANG_EN: i32 = 50259; // <|en|>
pub const LANG_LAST: i32 = 50358; // <|yue|>, last of the 100 large-v3 language tokens
pub const TRANSCRIBE: i32 = 50360; // <|transcribe|>
pub const NO_TS: i32 = 50364; // <|notimestamps|>
pub const TS_BEGIN: i32 = 50365; // <|0.00|>, first timestamp token
/// `begin_suppress_tokens` ([whitespace, eot]) at the first sampled token. WhisperKit's 88-id
/// non-speech suppress list is deliberately not applied: it corrupted real words.
pub const BEGIN_SUPPRESS: &[usize] = &[220, 50257];
/// Pass as the language token to let the model detect the language at the SOT step.
pub const AUTO_LANG: i32 = -1;

/// The decoder's input buffers, kept between windows by whoever owns this. Start with the default.
#[derive(Default)]
pub struct DecoderBuffers(Option<DecoderInputs>);

/// Where one window's decode time went.
pub struct DecodeTiming {
    pub decoder_steps: usize,
    pub cache_updates: usize,
    pub reused_inputs: bool,
    pub setup: Duration,
    pub decoder: Duration,
    pub logits: Duration,
    pub cache_copy: Duration,
    pub total: Duration,
}

/// One decoded window.
pub struct Decoded {
    /// Sampled ids, text and timestamp tokens, without the prompt and EOT.
    pub tokens: Vec<i32>,
    /// The language token in force: the detected one under [`AUTO_LANG`].
    pub language: i32,
    /// Every language token with its logit, best first; empty unless the language was detected.
    pub language_ranking: Vec<(i32, f32)>,
    pub timing: DecodeTiming,
}

/// The six decoder inputs, allocated once per engine and reset per window
/// (ORT-14). Fresh per-window allocation built two 9.2 MB f32 temporaries and
/// converted 4.6 M elements just to produce zeroed KV caches.
struct DecoderInputs {
    ids: Retained<MLMultiArray>,
    clen: Retained<MLMultiArray>,
    kc: Retained<MLMultiArray>,
    vc: Retained<MLMultiArray>,
    kpad: Retained<MLMultiArray>,
    kupd: Retained<MLMultiArray>,
}

// SAFETY: these arrays are owned solely by one `DecoderBuffers`, touched only
// synchronously inside `decode_greedy`, which takes it exclusively, and never
// shared. Moving that sole ownership to another thread is what an engine that is
// loaded and then handed to the ASR worker needs.
unsafe impl Send for DecoderInputs {}

impl DecoderInputs {
    /// Today's per-window construction, value for value.
    fn fresh(first_token: i32) -> Result<Self, String> {
        let ids = ml_i32(&[1], &[first_token])?;
        let clen = ml_i32(&[1], &[0])?;
        let kc = ml_f16(&[1, KV_DIM, 1, KV_MAX], &vec![0f32; KV_DIM * KV_MAX])?;
        let vc = ml_f16(&[1, KV_DIM, 1, KV_MAX], &vec![0f32; KV_DIM * KV_MAX])?;
        let kpad = ml_f16(&[1, KV_MAX], &vec![-10_000f32; KV_MAX])?;
        f16_set(&kpad, 0, 0.0);
        let kupd = ml_i32(&[1, KV_MAX], &vec![0i32; KV_MAX])?;
        i32_set(&kupd, 0, 1);
        Ok(Self {
            ids,
            clen,
            kc,
            vc,
            kpad,
            kupd,
        })
    }

    /// Reuse is only sound when every buffer is plain C-contiguous: the step
    /// loop (and `f16_set`/`i32_set`) index linearly. The opt-in aligned
    /// allocation probe can hand back padded arrays; those stay per-window.
    fn reusable(&self) -> bool {
        [
            &self.ids, &self.clen, &self.kc, &self.vc, &self.kpad, &self.kupd,
        ]
        .into_iter()
        .all(|array| is_c_contiguous(array))
    }

    /// Restore exactly the state `fresh` builds: the f16 bit patterns of 0.0
    /// and -10000.0 and the i32 masks, element for element.
    // `dataPointer` is the same raw access the bridge uses (deprecated in
    // favour of block-based accessors that cannot express in-place reuse).
    #[allow(deprecated)]
    fn reset(&self, first_token: i32) {
        i32_set(&self.ids, 0, first_token);
        i32_set(&self.clen, 0, 0);
        let zero = f16::from_f32(0.0).to_bits();
        fill_u16(&self.kc, KV_DIM * KV_MAX, zero);
        fill_u16(&self.vc, KV_DIM * KV_MAX, zero);
        fill_u16(&self.kpad, KV_MAX, f16::from_f32(-10_000.0).to_bits());
        f16_set(&self.kpad, 0, 0.0);
        // SAFETY: C-contiguous Int32 [1, KV_MAX] (checked by `reusable`).
        unsafe {
            let ptr = self.kupd.dataPointer().as_ptr() as *mut i32;
            std::slice::from_raw_parts_mut(ptr, KV_MAX).fill(0);
        }
        i32_set(&self.kupd, 0, 1);
    }
}

fn is_c_contiguous(array: &MLMultiArray) -> bool {
    // SAFETY: shape/strides are plain NSNumber arrays on a live MLMultiArray.
    let (shape, strides): (Vec<isize>, Vec<isize>) = unsafe {
        (
            array.shape().iter().map(|n| n.integerValue()).collect(),
            array.strides().iter().map(|n| n.integerValue()).collect(),
        )
    };
    if shape.len() != strides.len() {
        return false;
    }
    let mut expected = 1isize;
    for (dim, stride) in shape.iter().zip(strides.iter()).rev() {
        if *stride != expected {
            return false;
        }
        expected *= *dim;
    }
    true
}

/// Fill the first `count` 16-bit elements of a C-contiguous f16 array.
// `dataPointer` is the same raw access the bridge uses (deprecated in
// favour of block-based accessors that cannot express in-place reuse).
#[allow(deprecated)]
fn fill_u16(array: &MLMultiArray, count: usize, bits: u16) {
    // SAFETY: callers pass C-contiguous Float16 arrays of at least `count`
    // elements (checked by `DecoderInputs::reusable`).
    unsafe {
        let ptr = array.dataPointer().as_ptr() as *mut u16;
        std::slice::from_raw_parts_mut(ptr, count).fill(bits);
    }
}

/// Copy a `[1, KV_DIM, 1, 1]` f16 update into column `ti` of a C-contiguous
/// `[1, KV_DIM, 1, KV_MAX]` cache as raw f16 bits, honouring the source's real
/// strides. Equivalent to the `read_f16` + `f16_set` round trip (f16 -> f32 ->
/// f16 is exact for every non-NaN value) without the per-token Vec and the
/// 2 x 5120 conversions. Returns false (caller uses the old path) when the
/// source is not the expected f16 shape.
// `dataPointer` is the same raw access the bridge uses (deprecated in
// favour of block-based accessors that cannot express in-place reuse).
#[allow(deprecated)]
fn copy_kv_column(update: &MLMultiArray, cache: &MLMultiArray, ti: usize) -> bool {
    // SAFETY: shape/strides/dataType reads on a live MLMultiArray; the
    // pointer walk stays inside the logical extent those describe, and the
    // destination index `c * KV_MAX + ti` is inside the KV_DIM x KV_MAX cache.
    unsafe {
        if update.dataType() != objc2_core_ml::MLMultiArrayDataType::Float16 {
            return false;
        }
        let shape: Vec<usize> = update
            .shape()
            .iter()
            .map(|n| n.integerValue() as usize)
            .collect();
        let strides: Vec<isize> = update.strides().iter().map(|n| n.integerValue()).collect();
        if shape.len() != strides.len() || shape.iter().product::<usize>() != KV_DIM {
            return false;
        }
        // The single non-unit dim carries the KV_DIM channels (C order).
        let Some(axis) = shape.iter().position(|&d| d == KV_DIM) else {
            return false;
        };
        let stride = strides[axis];
        let src = update.dataPointer().as_ptr() as *const u16;
        let dst = cache.dataPointer().as_ptr() as *mut u16;
        for c in 0..KV_DIM {
            *dst.add(c * KV_MAX + ti) = *src.offset(c as isize * stride);
        }
        true
    }
}

/// Encoder embeddings to sampled ids. `predict` runs one step of the text decoder: the named
/// inputs, then the names of the wanted outputs, which come back in that order. An output is read
/// in full before the next call, so `predict` may reuse its arrays.
pub fn decode_greedy(
    buffers: &mut DecoderBuffers,
    encoder_output: &Retained<MLMultiArray>,
    lang_tok: i32,
    mut predict: impl FnMut(
        &[(&str, &Retained<MLMultiArray>)],
        &[&str],
    ) -> Result<Vec<Retained<MLMultiArray>>, String>,
) -> Result<Decoded, String> {
    let decode_started = Instant::now();
    // Timestamp mode (WhisperKit default `withoutTimestamps=false`): the initial
    // timestamp <|0.00|> is FORCED via the prompt (not sampled — matches the
    // disabled in-filter init-ts path in WhisperKit's TimestampRulesFilter).
    // AUTO (-1): seed the prompt with English as a placeholder; the real
    // language is read from the SOT-step prediction at ti==0 below and
    // written back into prompt[1] before it is forced at ti==1.
    let mut resolved_lang = lang_tok;
    let prompt_lang = if lang_tok == AUTO_LANG {
        LANG_EN
    } else {
        lang_tok
    };
    let mut prompt: Vec<i32> = vec![SOT, prompt_lang, TRANSCRIBE, TS_BEGIN];
    // 4 (SOT, lang, transcribe, <|0.00|>)
    let init_prompt = prompt.len();
    // Decoder inputs are mutated in place each step (CoreML reads at
    // predict time). `current` is the full token list (prompt + sampled),
    // exactly the `currentTokens` WhisperKit hands to every LogitsFilter.
    //
    // Reuse the caller's buffers (reset to the exact fresh state), or keep non-contiguous
    // ones for this window only.
    let mut owned_inputs: Option<DecoderInputs> = None;
    match buffers.0.as_mut() {
        Some(existing) => existing.reset(prompt[0]),
        None => {
            let built = DecoderInputs::fresh(prompt[0])?;
            if built.reusable() {
                buffers.0 = Some(built);
            } else {
                owned_inputs = Some(built);
            }
        }
    }
    let reused_inputs = owned_inputs.is_none();
    let inputs: &DecoderInputs = match (&owned_inputs, buffers.0.as_ref()) {
        (Some(owned), _) => owned,
        (None, Some(shared)) => shared,
        (None, None) => return Err("whisper decoder inputs unavailable".to_string()),
    };
    let DecoderInputs {
        ids,
        clen,
        kc,
        vc,
        kpad,
        kupd,
    } = inputs;

    let mut current: Vec<i32> = prompt.to_vec();
    let mut next = prompt[0];
    let cap = KV_MAX - 1;
    let mut decoder_time = Duration::ZERO;
    let mut logits_time = Duration::ZERO;
    let mut cache_time = Duration::ZERO;
    let mut decoder_steps = 0usize;
    let mut cache_updates = 0usize;
    let mut language_ranking: Vec<(i32, f32)> = Vec::new();
    let setup_time = decode_started.elapsed();
    for ti in 0..cap {
        if ti < init_prompt {
            next = prompt[ti]; // force the prompt prefix (incl. the <|0.00|>)
        }
        i32_set(ids, 0, next);
        i32_set(clen, 0, ti as i32);
        let decoder_started = Instant::now();
        let outs = predict(
            &[
                ("input_ids", ids),
                ("cache_length", clen),
                ("key_cache", kc),
                ("value_cache", vc),
                ("decoder_key_padding_mask", kpad),
                ("kv_cache_update_mask", kupd),
                ("encoder_output_embeds", encoder_output),
            ],
            &["logits", "key_cache_updates", "value_cache_updates"],
        )?;
        decoder_time += decoder_started.elapsed();
        decoder_steps += 1;
        let logits_started = Instant::now();
        // AUTO detection: the SOT step (ti==0) predicts the language token.
        // Argmax over the language-token range, lock it into the forced
        // prompt so ti==1 forces the detected language (not the placeholder).
        if resolved_lang == AUTO_LANG && ti == 0 {
            let logits = read_f16(&outs[0]);
            // All language tokens ranked, so a caller can report the runners-up.
            let mut ranked: Vec<(i32, f32)> = (LANG_EN..=LANG_LAST)
                .map(|t| (t, logits[t as usize]))
                .collect();
            ranked.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
            let best = ranked[0].0;
            resolved_lang = best;
            prompt[1] = best;
            current[1] = best;
            language_ranking = ranked;
        }
        // Sampling begins at the last prompt token (ti == init_prompt-1); earlier
        // steps just prefill the KV cache with the forced prompt.
        if ti >= init_prompt - 1 {
            let mut logits = read_f16(&outs[0]); // [1,1,VOCAB]
            apply_filters(&mut logits, &current, init_prompt, true);
            let sampled = argmax(&logits) as i32;
            if sampled == EOT {
                logits_time += logits_started.elapsed();
                break;
            }
            current.push(sampled);
            next = sampled;
        }
        logits_time += logits_started.elapsed();
        // write the [1,5120,1,1] update slice into cache[:,:,:,ti] in place
        let cache_started = Instant::now();
        // Both columns or neither: the fallback rewrites both from scratch.
        let copied = reused_inputs
            && copy_kv_column(&outs[1], kc, ti)
            && copy_kv_column(&outs[2], vc, ti);
        if !copied {
            let ku = read_f16(&outs[1]);
            let vu = read_f16(&outs[2]);
            for c in 0..KV_DIM {
                f16_set(kc, c * KV_MAX + ti, ku[c]);
                f16_set(vc, c * KV_MAX + ti, vu[c]);
            }
        }
        cache_time += cache_started.elapsed();
        cache_updates += 2;
        f16_set(kpad, ti + 1, 0.0);
        i32_set(kupd, ti, 0);
        i32_set(kupd, ti + 1, 1);
    }
    let timing = DecodeTiming {
        decoder_steps,
        cache_updates,
        reused_inputs,
        setup: setup_time,
        decoder: decoder_time,
        logits: logits_time,
        cache_copy: cache_time,
        total: decode_started.elapsed(),
    };
    Ok(Decoded {
        tokens: current[init_prompt..].to_vec(),
        language: resolved_lang,
        language_ranking,
        timing,
    })
}
