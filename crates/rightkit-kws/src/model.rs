//! Streaming Zipformer2 transducer, ported from Sherpa-ONNX 1.13.4
//! `online-zipformer2-transducer-model.cc` for batch size one.
//!
//! The encoder takes `x [1, T, feature_dim]` followed by its cached states in model
//! input order and returns `encoder_out` followed by the next states in the same order.
//! Initial states are built from the model metadata exactly as Sherpa builds them and
//! are checked against the shapes the graph declares.
//!
//! Two opt-in speed levers live here: [`Zipformer2Transducer::load`]'s `static_batch` pins
//! the encoder's free batch dimension `N` to 1, and [`Zipformer2Transducer::run_decoder_cached`]
//! serves decoder rows from a per-context cache. Two more speed levers, both default off and
//! both leaving every output bit-identical where their stated preconditions hold:
//! [`Zipformer2Transducer::run_encoder_reuse`] (the next encoder states are copied into
//! buffers kept from the previous call) and [`Zipformer2Transducer::run_decoder_table`]
//! (decoder rows for every context a keyword path can produce are computed once).

use std::collections::HashMap;
use std::path::Path;

use rightkit_onnx::ort;
use rightkit_onnx::ort::session::{Session, SessionInputValue};
use rightkit_onnx::ort::value::{Tensor, TensorRef};

use crate::error::{Error, Result};

/// One cached encoder state carried from chunk to chunk.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum StateTensor {
    F32 { shape: Vec<i64>, data: Vec<f32> },
    I64 { shape: Vec<i64>, data: Vec<i64> },
}

impl StateTensor {
    /// Refuses a shape with a negative dimension or more than [`MAX_STATE_VALUES`] values
    /// before allocating it.
    fn zeros_f32(shape: Vec<i64>) -> Result<Self> {
        let n = shape
            .iter()
            .try_fold(1usize, |n, &dim| {
                usize::try_from(dim).ok().and_then(|dim| n.checked_mul(dim))
            })
            .filter(|&n| n <= MAX_STATE_VALUES)
            .ok_or_else(|| {
                Error::Model(format!("encoder state shape {shape:?} is out of range"))
            })?;
        Ok(Self::F32 {
            shape,
            data: vec![0.0; n],
        })
    }

    fn shape(&self) -> &[i64] {
        match self {
            Self::F32 { shape, .. } | Self::I64 { shape, .. } => shape,
        }
    }

    fn input(&self) -> Result<SessionInputValue<'_>> {
        Ok(match self {
            Self::F32 { shape, data } => {
                TensorRef::from_array_view((shape.as_slice(), data.as_slice()))?.into()
            }
            Self::I64 { shape, data } => {
                TensorRef::from_array_view((shape.as_slice(), data.as_slice()))?.into()
            }
        })
    }
}

/// Largest value accepted for a size read from model metadata.
const MAX_METADATA_SIZE: i64 = 1 << 20;

/// Most encoder layers, over all stacks, a model may declare.
const MAX_ENCODER_LAYERS: i64 = 1024;

/// Most values one encoder state tensor may hold.
const MAX_STATE_VALUES: usize = 1 << 24;

/// A metadata size as a positive count no larger than [`MAX_METADATA_SIZE`].
fn metadata_size(value: i64, key: &str, file: &Path) -> Result<usize> {
    usize::try_from(value)
        .ok()
        .filter(|_| (1..=MAX_METADATA_SIZE).contains(&value))
        .ok_or_else(|| {
            Error::Model(format!(
                "{}: metadata `{key}` = {value} is out of range",
                file.display()
            ))
        })
}

/// Encoder output for one chunk: `frames` rows of `dim` values.
pub(crate) struct EncoderOut {
    pub frames: usize,
    pub dim: usize,
    pub data: Vec<f32>,
}

impl EncoderOut {
    pub(crate) fn frame(&self, t: usize) -> &[f32] {
        &self.data[t * self.dim..(t + 1) * self.dim]
    }
}

pub(crate) struct Zipformer2Transducer {
    encoder: Session,
    decoder: Session,
    joiner: Session,
    /// `T`: feature frames fed per encoder call.
    chunk_size: usize,
    /// `decode_chunk_len`: feature frames the stream advances per call.
    chunk_shift: usize,
    feature_dim: usize,
    vocab_size: usize,
    context_size: usize,
    init_states: Vec<StateTensor>,
    /// Decoder output row per `context_size`-token context ([`Self::run_decoder_cached`]).
    decoder_cache: HashMap<Vec<i64>, Box<[f32]>>,
    /// The previous call's state buffers, reused by [`Self::run_encoder_reuse`].
    state_spare: Vec<StateTensor>,
    /// Decoder rows precomputed for the finite set of keyword-path contexts
    /// ([`Self::extend_keyword_table`]); never cleared, keyed by context alone.
    keyword_table: HashMap<Vec<i64>, Box<[f32]>>,
}

/// Rows [`Zipformer2Transducer::run_decoder_cached`] keeps before it starts over (1.3 KB
/// each for the 320-dim decoder, so at most 2.6 MB).
pub(crate) const DECODER_CACHE_ROWS: usize = 2048;

fn session(path: &Path, threads: usize) -> Result<Session> {
    rightkit_onnx::SessionOptions::new(rightkit_onnx::ExecutionProvider::Cpu)
        .with_threads(Some(threads.max(1)))
        .build_from_file(path)
        .map_err(|e| Error::Model(format!("load {}: {e}", path.display())))
}

/// The encoder's free batch dimension.
const BATCH_DIM: &str = "N";

/// [`session`] with the free dimension `N` pinned to 1, so ONNX Runtime constant-folds the
/// encoder's shape subgraphs at load. `rightkit_onnx::SessionOptions` has no dimension
/// override, so this builds the CPU session the way it does (shared-pool opt-out for explicit
/// threads, intra-op threads, the KleidiAI disable when one is forced) plus the override.
fn static_batch_session(path: &Path, threads: usize) -> Result<Session> {
    use rightkit_onnx::{environment, kleidiai};
    let fail =
        |what: &str, e: ort::Error| Error::Model(format!("load {}: {what}: {e}", path.display()));
    if !path.is_file() {
        return Err(Error::Model(format!(
            "load {}: no such file",
            path.display()
        )));
    }
    let env = environment::checked_environment()
        .map_err(|e| Error::Model(format!("load {}: environment: {e}", path.display())))?;
    let mut builder = Session::builder(env).map_err(|e| fail("session builder", e))?;
    if environment::shared_pool_active() {
        builder = builder
            .with_independent_thread_pool()
            .map_err(|e| fail("independent thread pool", e.into()))?;
    }
    builder = builder
        .with_intra_threads(threads.max(1))
        .map_err(|e| fail("intra threads", e.into()))?;
    if kleidiai::session_disables(false, cfg!(target_arch = "aarch64"), kleidiai::forced_off()) {
        builder = builder
            .with_config_entry(kleidiai::CONFIG_KEY_DISABLE, "1")
            .map_err(|e| fail("disable_kleidiai", e.into()))?;
    }
    builder = builder
        .with_dimension_override(BATCH_DIM, 1)
        .map_err(|e| fail("batch dimension override", e.into()))?;
    builder
        .commit_from_file(path)
        .map_err(|e| fail("commit", e))
}

fn meta(session: &Session, key: &str, file: &Path) -> Result<String> {
    session
        .metadata()?
        .custom(key)
        .ok_or_else(|| Error::Model(format!("{}: metadata `{key}` missing", file.display())))
}

fn meta_int(session: &Session, key: &str, file: &Path) -> Result<i64> {
    let raw = meta(session, key, file)?;
    raw.trim()
        .parse()
        .map_err(|_| Error::Model(format!("{}: metadata `{key}` = `{raw}`", file.display())))
}

fn meta_vec(session: &Session, key: &str, file: &Path) -> Result<Vec<i64>> {
    let raw = meta(session, key, file)?;
    raw.split(',')
        .map(|v| v.trim().parse())
        .collect::<std::result::Result<_, _>>()
        .map_err(|_| Error::Model(format!("{}: metadata `{key}` = `{raw}`", file.display())))
}

impl Zipformer2Transducer {
    pub(crate) fn load(
        encoder: &Path,
        decoder: &Path,
        joiner: &Path,
        feature_dim: usize,
        threads: usize,
        static_batch: bool,
    ) -> Result<Self> {
        let enc = if static_batch {
            static_batch_session(encoder, threads)?
        } else {
            session(encoder, threads)?
        };
        let model_type = meta(&enc, "model_type", encoder)?;
        if model_type != "zipformer2" {
            return Err(Error::Model(format!(
                "{}: model_type `{model_type}` is not zipformer2",
                encoder.display()
            )));
        }
        let encoder_dims = meta_vec(&enc, "encoder_dims", encoder)?;
        let query_head_dims = meta_vec(&enc, "query_head_dims", encoder)?;
        let value_head_dims = meta_vec(&enc, "value_head_dims", encoder)?;
        let num_heads = meta_vec(&enc, "num_heads", encoder)?;
        let num_layers = meta_vec(&enc, "num_encoder_layers", encoder)?;
        let kernels = meta_vec(&enc, "cnn_module_kernels", encoder)?;
        let left_context = meta_vec(&enc, "left_context_len", encoder)?;
        let chunk_size = metadata_size(meta_int(&enc, "T", encoder)?, "T", encoder)?;
        let chunk_shift = metadata_size(
            meta_int(&enc, "decode_chunk_len", encoder)?,
            "decode_chunk_len",
            encoder,
        )?;
        let stacks = encoder_dims.len();
        for (name, v) in [
            ("query_head_dims", &query_head_dims),
            ("value_head_dims", &value_head_dims),
            ("num_heads", &num_heads),
            ("num_encoder_layers", &num_layers),
            ("cnn_module_kernels", &kernels),
            ("left_context_len", &left_context),
        ] {
            if v.len() != stacks {
                return Err(Error::Model(format!(
                    "{}: metadata `{name}` has {} entries for {stacks} stacks",
                    encoder.display(),
                    v.len()
                )));
            }
        }
        for (name, values) in [
            ("encoder_dims", &encoder_dims),
            ("query_head_dims", &query_head_dims),
            ("value_head_dims", &value_head_dims),
            ("num_heads", &num_heads),
            ("num_encoder_layers", &num_layers),
            ("cnn_module_kernels", &kernels),
            ("left_context_len", &left_context),
        ] {
            for &value in values {
                metadata_size(value, name, encoder)?;
            }
        }
        if num_layers.iter().sum::<i64>() > MAX_ENCODER_LAYERS {
            return Err(Error::Model(format!(
                "{}: metadata `num_encoder_layers` totals more than {MAX_ENCODER_LAYERS}",
                encoder.display()
            )));
        }
        if chunk_shift > chunk_size {
            return Err(Error::Model(format!(
                "{}: decode_chunk_len {chunk_shift} invalid for T {chunk_size}",
                encoder.display()
            )));
        }

        // GetEncoderInitStates.
        let mut init_states = Vec::new();
        for i in 0..stacks {
            let key_dim = query_head_dims[i] * num_heads[i];
            let value_dim = value_head_dims[i] * num_heads[i];
            let nonlin_attn_head_dim = 3 * encoder_dims[i] / 4;
            for _ in 0..num_layers[i] {
                init_states.push(StateTensor::zeros_f32(vec![left_context[i], 1, key_dim])?);
                init_states.push(StateTensor::zeros_f32(vec![
                    1,
                    1,
                    left_context[i],
                    nonlin_attn_head_dim,
                ])?);
                init_states.push(StateTensor::zeros_f32(vec![left_context[i], 1, value_dim])?);
                init_states.push(StateTensor::zeros_f32(vec![left_context[i], 1, value_dim])?);
                init_states.push(StateTensor::zeros_f32(vec![
                    1,
                    encoder_dims[i],
                    kernels[i] / 2,
                ])?);
                init_states.push(StateTensor::zeros_f32(vec![
                    1,
                    encoder_dims[i],
                    kernels[i] / 2,
                ])?);
            }
        }
        let embed_dim = (((feature_dim as i64 - 1) / 2) - 1) / 2;
        init_states.push(StateTensor::zeros_f32(vec![1, 128, 3, embed_dim])?);
        init_states.push(StateTensor::I64 {
            shape: vec![1],
            data: vec![0],
        });

        let inputs = enc.inputs();
        // `x [N, T, feature_dim]`: a fixed dimension must agree with the metadata and the
        // feature config; a free one (negative) is accepted.
        let x = inputs
            .first()
            .and_then(|i| i.dtype().tensor_shape().map(|s| s.to_vec()));
        let fits = x.as_ref().is_some_and(|d| {
            d.len() == 3
                && (d[1] < 0 || d[1] == chunk_size as i64)
                && (d[2] < 0 || d[2] == feature_dim as i64)
        });
        if !fits {
            return Err(Error::Model(format!(
                "{}: input x declares {x:?}; the config gives [N, {chunk_size}, {feature_dim}]",
                encoder.display()
            )));
        }
        if static_batch {
            // The override names a dimension the graph must have; a graph without it would
            // load unchanged and silently run the dynamic path.
            if x.as_ref().and_then(|s| s.first()) != Some(&1) {
                return Err(Error::Model(format!(
                    "{}: static_batch: input x declares {x:?}, not a batch of 1 after pinning `{BATCH_DIM}`",
                    encoder.display()
                )));
            }
        }
        if inputs.len() != init_states.len() + 1 || enc.outputs().len() != inputs.len() {
            return Err(Error::Model(format!(
                "{}: {} inputs / {} outputs, expected {} of each",
                encoder.display(),
                inputs.len(),
                enc.outputs().len(),
                init_states.len() + 1
            )));
        }
        for (outlet, state) in inputs[1..].iter().zip(&init_states) {
            let declared = outlet.dtype().tensor_shape().map(|s| s.to_vec());
            let compatible = declared.as_ref().is_some_and(|d| {
                d.len() == state.shape().len()
                    && d.iter()
                        .zip(state.shape())
                        .all(|(want, got)| *want < 0 || want == got)
            });
            if !compatible {
                return Err(Error::Model(format!(
                    "{}: input `{}` declares {declared:?}; metadata gives {:?}",
                    encoder.display(),
                    outlet.name(),
                    state.shape()
                )));
            }
        }

        let dec = session(decoder, threads)?;
        let vocab_size = metadata_size(
            meta_int(&dec, "vocab_size", decoder)?,
            "vocab_size",
            decoder,
        )?;
        let context_size = metadata_size(
            meta_int(&dec, "context_size", decoder)?,
            "context_size",
            decoder,
        )?;
        let join = session(joiner, threads)?;
        Ok(Self {
            encoder: enc,
            decoder: dec,
            joiner: join,
            chunk_size,
            chunk_shift,
            feature_dim,
            vocab_size,
            context_size,
            init_states,
            decoder_cache: HashMap::new(),
            state_spare: Vec::new(),
            keyword_table: HashMap::new(),
        })
    }

    pub(crate) fn chunk_size(&self) -> usize {
        self.chunk_size
    }

    pub(crate) fn chunk_shift(&self) -> usize {
        self.chunk_shift
    }

    pub(crate) fn vocab_size(&self) -> usize {
        self.vocab_size
    }

    pub(crate) fn context_size(&self) -> usize {
        self.context_size
    }

    pub(crate) fn init_states(&self) -> Vec<StateTensor> {
        self.init_states.clone()
    }

    /// One encoder call on `chunk_size` frames; `states` is replaced by the next states.
    pub(crate) fn run_encoder(
        &mut self,
        features: &[f32],
        states: &mut Vec<StateTensor>,
    ) -> Result<EncoderOut> {
        self.run_encoder_with(features, states, false)
    }

    /// [`Self::run_encoder`] that writes the next states into the buffers the previous call
    /// left behind instead of allocating new ones: the same values copied from the same
    /// encoder outputs, so every result is identical; only the allocations differ.
    pub(crate) fn run_encoder_reuse(
        &mut self,
        features: &[f32],
        states: &mut Vec<StateTensor>,
    ) -> Result<EncoderOut> {
        self.run_encoder_with(features, states, true)
    }

    fn run_encoder_with(
        &mut self,
        features: &[f32],
        states: &mut Vec<StateTensor>,
        reuse: bool,
    ) -> Result<EncoderOut> {
        let x_shape = [1i64, self.chunk_size as i64, self.feature_dim as i64];
        let mut inputs: Vec<SessionInputValue<'_>> = Vec::with_capacity(states.len() + 1);
        inputs.push(TensorRef::from_array_view((x_shape, features))?.into());
        for state in states.iter() {
            inputs.push(state.input()?);
        }
        let outputs = self.encoder.run(inputs.as_slice())?;
        let (shape, data) = outputs[0].try_extract_tensor::<f32>()?;
        if shape.len() != 3 || shape[0] != 1 {
            return Err(Error::Model(format!("encoder_out shape {shape:?}")));
        }
        let out = EncoderOut {
            frames: shape[1] as usize,
            dim: shape[2] as usize,
            data: data.to_vec(),
        };
        if reuse {
            // The spare buffers hold the states from two calls ago; each is cleared and
            // refilled with this call's output, so nothing stale survives.
            let mut next = std::mem::take(&mut self.state_spare);
            next.truncate(states.len());
            for (i, previous) in states.iter().enumerate() {
                let value = &outputs[i + 1];
                match previous {
                    StateTensor::F32 { .. } => {
                        let (shape, data) = value.try_extract_tensor::<f32>()?;
                        match next.get_mut(i) {
                            Some(StateTensor::F32 {
                                shape: kept_shape,
                                data: kept_data,
                            }) => {
                                kept_shape.clear();
                                kept_shape.extend(shape.iter().copied());
                                kept_data.clear();
                                kept_data.extend_from_slice(data);
                            }
                            Some(slot) => {
                                *slot = StateTensor::F32 {
                                    shape: shape.to_vec(),
                                    data: data.to_vec(),
                                };
                            }
                            None => next.push(StateTensor::F32 {
                                shape: shape.to_vec(),
                                data: data.to_vec(),
                            }),
                        }
                    }
                    StateTensor::I64 { .. } => {
                        let (shape, data) = value.try_extract_tensor::<i64>()?;
                        match next.get_mut(i) {
                            Some(StateTensor::I64 {
                                shape: kept_shape,
                                data: kept_data,
                            }) => {
                                kept_shape.clear();
                                kept_shape.extend(shape.iter().copied());
                                kept_data.clear();
                                kept_data.extend_from_slice(data);
                            }
                            Some(slot) => {
                                *slot = StateTensor::I64 {
                                    shape: shape.to_vec(),
                                    data: data.to_vec(),
                                };
                            }
                            None => next.push(StateTensor::I64 {
                                shape: shape.to_vec(),
                                data: data.to_vec(),
                            }),
                        }
                    }
                }
            }
            std::mem::swap(states, &mut next);
            self.state_spare = next;
            return Ok(out);
        }
        let mut next = Vec::with_capacity(states.len());
        for (i, previous) in states.iter().enumerate() {
            let value = &outputs[i + 1];
            next.push(match previous {
                StateTensor::F32 { .. } => {
                    let (shape, data) = value.try_extract_tensor::<f32>()?;
                    StateTensor::F32 {
                        shape: shape.to_vec(),
                        data: data.to_vec(),
                    }
                }
                StateTensor::I64 { .. } => {
                    let (shape, data) = value.try_extract_tensor::<i64>()?;
                    StateTensor::I64 {
                        shape: shape.to_vec(),
                        data: data.to_vec(),
                    }
                }
            });
        }
        *states = next;
        Ok(out)
    }

    /// Decoder output for `rows` contexts (`rows * context_size` token ids).
    pub(crate) fn run_decoder(&mut self, contexts: Vec<i64>) -> Result<(usize, Vec<f32>)> {
        let rows = contexts.len() / self.context_size;
        let y = Tensor::from_array(([rows as i64, self.context_size as i64], contexts))?;
        let outputs = self.decoder.run(ort::inputs![y])?;
        let (shape, data) = outputs[0].try_extract_tensor::<f32>()?;
        if shape.len() != 2 || shape[0] != rows as i64 || shape[1] <= 0 {
            return Err(Error::Model(format!(
                "decoder output shape {:?}, expected [{rows}, dim]",
                &shape[..]
            )));
        }
        Ok((shape[1] as usize, data.to_vec()))
    }

    /// [`Self::run_decoder`] through the per-context row cache: the decoder runs once, as one
    /// batch, on the contexts not cached yet (first-seen order), and the rows come back in
    /// `contexts` order. Equal to [`Self::run_decoder`] only where the decoder's rows do not
    /// depend on the batch they are computed in (`kws_decoder_is_batch_invariant`). The cache
    /// starts over once it would exceed [`DECODER_CACHE_ROWS`].
    pub(crate) fn run_decoder_cached(&mut self, contexts: &[i64]) -> Result<(usize, Vec<f32>)> {
        let cs = self.context_size;
        let mut misses = self.uncached(contexts);
        if self.decoder_cache.len() + misses.len() / cs > DECODER_CACHE_ROWS {
            // Start over; every context is a miss again.
            self.decoder_cache.clear();
            misses = self.uncached(contexts);
        }
        if !misses.is_empty() {
            let (dim, rows) = self.run_decoder(misses.clone())?;
            for (c, row) in misses.chunks_exact(cs).zip(rows.chunks_exact(dim)) {
                self.decoder_cache.insert(c.to_vec(), row.into());
            }
        }
        let mut out = Vec::with_capacity(contexts.len() / cs * self.decoder_row_dim());
        for c in contexts.chunks_exact(cs) {
            out.extend_from_slice(&self.decoder_cache[c]);
        }
        Ok((self.decoder_row_dim(), out))
    }

    /// Rows and bytes (row values plus context keys; not the map's own overhead) the keyword
    /// table holds.
    pub(crate) fn keyword_table_stats(&self) -> (usize, usize) {
        let bytes = self
            .keyword_table
            .iter()
            .map(|(key, row)| {
                key.len() * std::mem::size_of::<i64>() + row.len() * std::mem::size_of::<f32>()
            })
            .sum();
        (self.keyword_table.len(), bytes)
    }

    /// Add decoder rows for `contexts` (`n * context_size` ids) to the keyword table, in one
    /// decoder batch, skipping contexts already in it. All or nothing against the AGGREGATE
    /// cap: when the rows already held plus the new ones would exceed `max_total`, nothing is
    /// added and `false` comes back (the caller then does not use the table).
    pub(crate) fn extend_keyword_table(
        &mut self,
        contexts: &[i64],
        max_total: usize,
    ) -> Result<bool> {
        let cs = self.context_size;
        let mut fresh: Vec<i64> = Vec::new();
        for c in contexts.chunks_exact(cs) {
            if !self.keyword_table.contains_key(c) && !fresh.chunks_exact(cs).any(|f| f == c) {
                fresh.extend_from_slice(c);
            }
        }
        if self.keyword_table.len() + fresh.len() / cs > max_total {
            return Ok(false);
        }
        if fresh.is_empty() {
            return Ok(true);
        }
        let (dim, rows) = self.run_decoder(fresh.clone())?;
        for (c, row) in fresh.chunks_exact(cs).zip(rows.chunks_exact(dim)) {
            self.keyword_table.insert(c.to_vec(), row.into());
        }
        Ok(true)
    }

    /// [`Self::run_decoder`] served from the keyword table: rows for contexts in the table
    /// come from it; the rest (a context no keyword path produces) run through
    /// [`Self::run_decoder`] as one batch in first-seen order and are not stored. Rows come
    /// back in `contexts` order. Equal to [`Self::run_decoder`] only where the decoder's rows
    /// do not depend on the batch they are computed in, the same precondition as
    /// [`Self::run_decoder_cached`] (`kws_decoder_is_batch_invariant`).
    pub(crate) fn run_decoder_table(&mut self, contexts: &[i64]) -> Result<(usize, Vec<f32>)> {
        let cs = self.context_size;
        let mut misses: Vec<i64> = Vec::new();
        for c in contexts.chunks_exact(cs) {
            if !self.keyword_table.contains_key(c) && !misses.chunks_exact(cs).any(|m| m == c) {
                misses.extend_from_slice(c);
            }
        }
        let mut miss_dim = 0;
        let mut miss_rows: Vec<f32> = Vec::new();
        if !misses.is_empty() {
            let (dim, rows) = self.run_decoder(misses.clone())?;
            miss_dim = dim;
            miss_rows = rows;
        }
        let table_dim = self
            .keyword_table
            .values()
            .next()
            .map_or(0, |row| row.len());
        let dim = if table_dim != 0 { table_dim } else { miss_dim };
        let mut out = Vec::with_capacity(contexts.len() / cs * dim);
        for c in contexts.chunks_exact(cs) {
            if let Some(row) = self.keyword_table.get(c) {
                out.extend_from_slice(row);
            } else {
                let at = misses
                    .chunks_exact(cs)
                    .position(|m| m == c)
                    .expect("a missed context was decoded");
                out.extend_from_slice(&miss_rows[at * miss_dim..(at + 1) * miss_dim]);
            }
        }
        Ok((dim, out))
    }

    /// The distinct contexts in `contexts` that have no cached row, in first-seen order.
    fn uncached(&self, contexts: &[i64]) -> Vec<i64> {
        let cs = self.context_size;
        let mut misses: Vec<i64> = Vec::new();
        for c in contexts.chunks_exact(cs) {
            if !self.decoder_cache.contains_key(c) && !misses.chunks_exact(cs).any(|m| m == c) {
                misses.extend_from_slice(c);
            }
        }
        misses
    }

    fn decoder_row_dim(&self) -> usize {
        self.decoder_cache
            .values()
            .next()
            .map_or(0, |row| row.len())
    }

    /// Drop every cached decoder row.
    pub(crate) fn clear_decoder_cache(&mut self) {
        self.decoder_cache.clear();
    }

    /// Joiner logits `[rows, vocab_size]` for paired encoder and decoder rows.
    pub(crate) fn run_joiner(
        &mut self,
        encoder_rows: &[f32],
        decoder_rows: &[f32],
        rows: usize,
    ) -> Result<Vec<f32>> {
        let enc_dim = encoder_rows.len() / rows;
        let dec_dim = decoder_rows.len() / rows;
        let enc = TensorRef::from_array_view(([rows as i64, enc_dim as i64], encoder_rows))?;
        let dec = TensorRef::from_array_view(([rows as i64, dec_dim as i64], decoder_rows))?;
        let outputs = self.joiner.run(ort::inputs![enc, dec])?;
        let (shape, data) = outputs[0].try_extract_tensor::<f32>()?;
        if shape.len() != 2 || shape[0] != rows as i64 || shape[1] as usize != self.vocab_size {
            return Err(Error::Model(format!("joiner logit shape {shape:?}")));
        }
        Ok(data.to_vec())
    }
}
