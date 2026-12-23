//! UniFFI dictation session for Kotlin shells (feature `session`): load a Parakeet TDT ONNX model,
//! buffer 16 kHz mono PCM16, condition and greedy-decode it at finish, and optionally polish the
//! text with a BYOK provider from [`rightkit_llm::presets`]. Model ids, the polish instruction and
//! the user agent are the host's; nothing here names a product.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use rightkit_asr::onnx_tdt::{decode_greedy, ExecutionProvider, OnnxAsr, SessionOptions};
use rightkit_asr::parakeet_core::{assemble_timed_pieces, DetokPolicy};
use rightkit_dictation_core::audio_conditioning::condition_for_asr;
use rightkit_llm::http::{Client, ClientConfig, ProxyMode, TrustRoots};
use rightkit_llm::presets::{self, Preset};
use rightkit_llm::{ChatRequest, Message, StaticCredentials};

const SAMPLE_RATE: u32 = 16_000;
const HOP_LENGTH: usize = 160;
const CONDITIONING_POLICY: &str = "asr_simple_gain_hpf";
/// Safety bound on symbols emitted at one encoder frame.
const MAX_SYMBOLS_PER_FRAME: usize = 10;
/// Five minutes of audio per session.
const MAX_SESSION_SAMPLES: usize = SAMPLE_RATE as usize * 300;

#[derive(Debug, uniffi::Error)]
#[uniffi(flat_error)]
pub enum CoreError {
    Runtime(String),
    ModelNotLoaded,
    UnknownProvider(String),
    NoKeyResolver,
    KeyMissing,
    Network(String),
    NoSession,
    SessionTooLong,
}

impl std::fmt::Display for CoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CoreError::Runtime(m) => write!(f, "runtime: {m}"),
            CoreError::UnknownProvider(p) => write!(f, "unknown provider: {p}"),
            CoreError::NoKeyResolver => write!(f, "no key resolver registered"),
            CoreError::KeyMissing => write!(f, "key missing"),
            CoreError::Network(m) => write!(f, "network: {m}"),
            CoreError::ModelNotLoaded => write!(f, "model not loaded"),
            CoreError::NoSession => write!(f, "no active session"),
            CoreError::SessionTooLong => write!(f, "session too long"),
        }
    }
}

impl std::error::Error for CoreError {}

#[derive(Debug, Clone, uniffi::Record)]
pub struct Transcript {
    pub text: String,
    pub audio_seconds: f32,
}

/// What the host chooses for one polish call. `provider` is a [`rightkit_llm::presets`] id.
#[derive(Debug, Clone, uniffi::Record)]
pub struct PolishOptions {
    pub provider: String,
    pub model: String,
    pub instruction: String,
    pub user_agent: String,
}

/// Host-side BYOK lookup. Return null when no key is stored for `key_ref`.
#[uniffi::export(with_foreign)]
pub trait KeyResolver: Send + Sync {
    fn resolve(&self, key_ref: String) -> Option<String>;
}

struct Inner {
    model: Option<OnnxAsr>,
    pcm: Option<Vec<i16>>,
}

/// One dictation engine. A host holds a single instance per process.
#[derive(uniffi::Object)]
pub struct DictationCore {
    files_dir: PathBuf,
    inner: Mutex<Inner>,
    keys: Mutex<Option<Arc<dyn KeyResolver>>>,
}

impl DictationCore {
    fn unbound(files_dir: PathBuf) -> Self {
        Self {
            files_dir,
            inner: Mutex::new(Inner {
                model: None,
                pcm: None,
            }),
            keys: Mutex::new(None),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|p| p.into_inner())
    }
}

fn append_pcm(pcm: &mut Option<Vec<i16>>, samples: &[i16]) -> Result<(), CoreError> {
    let pcm = pcm.as_mut().ok_or(CoreError::NoSession)?;
    if pcm.len() + samples.len() > MAX_SESSION_SAMPLES {
        return Err(CoreError::SessionTooLong);
    }
    pcm.extend_from_slice(samples);
    Ok(())
}

/// The preset and its credentials, or why the call cannot be made. Never logs the key.
fn credentials_for(
    provider: &str,
    resolver: Option<Arc<dyn KeyResolver>>,
    key_ref: String,
) -> Result<(&'static Preset, StaticCredentials), CoreError> {
    let preset = presets::preset(provider)
        .ok_or_else(|| CoreError::UnknownProvider(provider.to_string()))?;
    let mut credentials = StaticCredentials::default();
    if preset.requires_credential {
        let resolver = resolver.ok_or(CoreError::NoKeyResolver)?;
        let key = resolver
            .resolve(key_ref)
            .map(|k| k.trim().to_string())
            .filter(|k| !k.is_empty())
            .ok_or(CoreError::KeyMissing)?;
        credentials = credentials.with(preset.id, &key);
    }
    Ok((preset, credentials))
}

#[uniffi::export]
impl DictationCore {
    /// Binds `libonnxruntime.so` from `native_lib_dir`. Relative model paths resolve under
    /// `files_dir`.
    #[uniffi::constructor]
    pub fn new(files_dir: String, native_lib_dir: String) -> Result<Arc<Self>, CoreError> {
        let ort = Path::new(&native_lib_dir).join("libonnxruntime.so");
        rightkit_onnx::configure_runtime([rightkit_onnx::RuntimeCandidate::new(
            ort,
            rightkit_onnx::CandidateSource::Explicit,
        )])
        .map_err(|e| CoreError::Runtime(format!("bind onnxruntime: {e}")))?;
        Ok(Arc::new(Self::unbound(PathBuf::from(files_dir))))
    }

    pub fn set_key_resolver(&self, resolver: Arc<dyn KeyResolver>) {
        *self.keys.lock().unwrap_or_else(|p| p.into_inner()) = Some(resolver);
    }

    /// Blocking and heavy.
    pub fn load_model(&self, path: String) -> Result<(), CoreError> {
        let p = Path::new(&path);
        let dir = if p.is_absolute() {
            p.to_path_buf()
        } else {
            self.files_dir.join(p)
        };
        let model = OnnxAsr::load(&dir, SessionOptions::new(ExecutionProvider::Cpu))
            .map_err(|e| CoreError::Runtime(e.to_string()))?;
        self.lock().model = Some(model);
        Ok(())
    }

    pub fn is_model_loaded(&self) -> bool {
        self.lock().model.is_some()
    }

    /// Starts a session, discarding any unfinished one.
    pub fn session_start(&self) -> Result<(), CoreError> {
        let mut g = self.lock();
        if g.model.is_none() {
            return Err(CoreError::ModelNotLoaded);
        }
        g.pcm = Some(Vec::new());
        Ok(())
    }

    /// 16 kHz mono PCM16.
    pub fn push_pcm(&self, samples: Vec<i16>) -> Result<(), CoreError> {
        append_pcm(&mut self.lock().pcm, &samples)
    }

    /// Decodes the whole session. Blocking.
    pub fn session_finish(&self) -> Result<Transcript, CoreError> {
        let mut g = self.lock();
        let pcm = g.pcm.take().ok_or(CoreError::NoSession)?;
        let model = g.model.as_mut().ok_or(CoreError::ModelNotLoaded)?;
        let audio_seconds = pcm.len() as f32 / SAMPLE_RATE as f32;
        if pcm.is_empty() {
            return Ok(Transcript {
                text: String::new(),
                audio_seconds,
            });
        }
        let raw: Vec<f32> = pcm.iter().map(|s| *s as f32 / 32768.0).collect();
        let conditioned = condition_for_asr(&raw, SAMPLE_RATE, CONDITIONING_POLICY);
        tracing::info!(
            samples = conditioned.len(),
            policy = CONDITIONING_POLICY,
            "condition_for_asr applied"
        );
        let pieces = decode_greedy(
            model,
            &conditioned,
            SAMPLE_RATE,
            HOP_LENGTH,
            MAX_SYMBOLS_PER_FRAME,
        )
        .map_err(|e| CoreError::Runtime(e.to_string()))?;
        let result = assemble_timed_pieces(&pieces, DetokPolicy::canonical_rust());
        tracing::info!(pieces = pieces.len(), "canonical detok applied");
        Ok(Transcript {
            text: result.text,
            audio_seconds,
        })
    }

    /// One blocking completion, without retries. `key_ref` is opaque and goes to the resolver.
    pub fn polish(
        &self,
        text: String,
        options: PolishOptions,
        key_ref: String,
    ) -> Result<String, CoreError> {
        let resolver = self.keys.lock().unwrap_or_else(|p| p.into_inner()).clone();
        let (preset, credentials) = credentials_for(&options.provider, resolver, key_ref)?;
        let client = Client::try_new(
            ClientConfig::legacy_ureq_parity(options.user_agent)
                .proxy(ProxyMode::Environment)
                .trust(TrustRoots::Bundled),
        )
        .map_err(|e| CoreError::Network(e.to_string()))?;
        let llm = presets::build(preset.id, None, client, Arc::new(credentials))
            .ok_or_else(|| CoreError::UnknownProvider(options.provider.clone()))?;
        let mut request =
            ChatRequest::new(options.model, vec![Message::user(text)]).without_retries();
        request.system = Some(options.instruction);
        let response = llm
            .complete(&request)
            .map_err(|e| CoreError::Network(e.to_string()))?;
        let out = response.text().trim().to_string();
        if out.is_empty() {
            Err(CoreError::Network("empty response".into()))
        } else {
            Ok(out)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A key store holding one fixed answer.
    struct Keys(Option<&'static str>);

    impl KeyResolver for Keys {
        fn resolve(&self, _key_ref: String) -> Option<String> {
            self.0.map(str::to_string)
        }
    }

    fn refusal(provider: &str, resolver: Option<Keys>) -> String {
        let resolver = resolver.map(|k| Arc::new(k) as Arc<dyn KeyResolver>);
        match credentials_for(provider, resolver, "ref".into()) {
            Ok(_) => "ok".into(),
            Err(e) => e.to_string(),
        }
    }

    #[test]
    fn a_fresh_core_refuses_session_calls() {
        let core = DictationCore::unbound(PathBuf::from("files"));
        assert!(!core.is_model_loaded());
        assert!(matches!(
            core.session_start(),
            Err(CoreError::ModelNotLoaded)
        ));
        assert!(matches!(core.push_pcm(vec![0]), Err(CoreError::NoSession)));
        assert!(matches!(core.session_finish(), Err(CoreError::NoSession)));
    }

    #[test]
    fn pcm_is_bounded_and_a_refused_frame_is_not_kept() {
        let mut pcm = Some(vec![0; MAX_SESSION_SAMPLES - 1]);
        assert!(append_pcm(&mut pcm, &[1]).is_ok());
        assert!(matches!(
            append_pcm(&mut pcm, &[2]),
            Err(CoreError::SessionTooLong)
        ));
        assert_eq!(pcm.map(|p| p.len()), Some(MAX_SESSION_SAMPLES));
    }

    #[test]
    fn polish_credentials_are_checked_before_any_request() {
        assert_eq!(refusal("nope", None), "unknown provider: nope");
        assert_eq!(refusal("groq", None), "no key resolver registered");
        assert_eq!(refusal("groq", Some(Keys(None))), "key missing");
        assert_eq!(refusal("openrouter", Some(Keys(Some("  ")))), "key missing");
        assert_eq!(refusal("nvidia", Some(Keys(Some(" k ")))), "ok");
        assert_eq!(refusal("ollama", None), "ok");
    }
}
