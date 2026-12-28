use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError, RwLock, Weak};
use std::time::{Duration, Instant};

use rightkit_embed::{EmbedError, EmbedderConfig, ExecutionProvider};
use rightkit_memory_core::{EmbedProviderReport, Embedder};
use rightkit_models::suite::catalog::{embedding_gemma_q4_spec, SpecSource};
use rightkit_models::suite::lease::{current_holder, ModelLease};
use rightkit_models::suite::paths::models_root;
use rightkit_models::{
    ErrorCode, Event, FileSpec, InstallOptions, ModelSpec, RevisionSpec, Store, VerifyMode,
};

use crate::store::{MemoryStore, ModelReadiness};
use crate::wake::{Wake, BACKSTOP};

const APP: &str = crate::paths::MODEL_LEASE_NAME;
const STORE_APP: &str = crate::paths::MODEL_STORE_APP;
const FAMILY: &str = "embeddinggemma2";
const PROVIDER_ENV: &str = "EMBED_PROVIDER";
const RETRY_AFTER: Duration = Duration::from_secs(15 * 60);
const RETRY_IN_USE: Duration = Duration::from_secs(30);
const IDLE_UNLOAD: Duration = Duration::from_secs(5 * 60);
const DIMENSION: usize = 768;

static STATUS: RwLock<Option<ModelStatus>> = RwLock::new(None);
static REQUEST: OnceLock<Wake> = OnceLock::new();
static PIPELINE_ID: OnceLock<String> = OnceLock::new();
static LAST_USE: Mutex<Option<Instant>> = Mutex::new(None);
static REPAIRED: AtomicBool = AtomicBool::new(false);
static SERVING: Mutex<Weak<ResidentEmbedder>> = Mutex::new(Weak::new());
static EMBEDDING: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Debug)]
pub struct ModelStatus {
    pub readiness: ModelReadiness,
    pub detail: Option<String>,
    pub model_id: Option<String>,
    pub fingerprint: Option<String>,
    pub provider: Option<String>,
    pub downloaded: Option<bool>,
}

impl ModelStatus {
    fn new(readiness: ModelReadiness, detail: Option<String>) -> Self {
        Self {
            readiness,
            detail,
            model_id: None,
            fingerprint: None,
            provider: None,
            downloaded: None,
        }
    }

    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "state": self.readiness.code(),
            "temporary": self.readiness.is_temporary(),
            "reason": self.readiness.reason(),
            "lexicalFallback": self.readiness != ModelReadiness::Ready,
            "detail": self.detail,
            "model": self.model_id,
            "fingerprint": self.fingerprint,
            "provider": self.provider,
            "downloaded": self.downloaded,
        })
    }
}

pub fn status() -> ModelStatus {
    if let Some(status) = STATUS
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
    {
        return status;
    }
    if provider_setting().as_deref() == Some("off") {
        return ModelStatus::new(ModelReadiness::Off, None);
    }
    if cfg!(any(windows, target_os = "macos")) {
        ModelStatus::new(ModelReadiness::NotRequested, None)
    } else {
        ModelStatus::new(
            ModelReadiness::NotShipped,
            Some("there is no search model for this system".to_owned()),
        )
    }
}

fn publish(status: ModelStatus) {
    *STATUS.write().unwrap_or_else(PoisonError::into_inner) = Some(status);
}

fn touch() {
    *LAST_USE.lock().unwrap_or_else(PoisonError::into_inner) = Some(Instant::now());
}

fn idle_for() -> Duration {
    LAST_USE
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .map_or(Duration::ZERO, |used| used.elapsed())
}

pub(crate) fn request() {
    touch();
    if let Some(wake) = REQUEST.get() {
        wake.notify();
    }
}

/// Why no vector can be given now: code, words and whether asking again later can help.
pub(crate) type EmbedRefusal = (&'static str, &'static str, bool);

const BUSY: EmbedRefusal = (
    "embed_busy",
    "the search model is loading or occupied",
    true,
);

fn refusal(readiness: ModelReadiness, load: bool) -> Option<EmbedRefusal> {
    match readiness {
        ModelReadiness::Ready => None,
        ModelReadiness::Off | ModelReadiness::NotShipped => Some((
            "embed_unavailable",
            "there is no search model on this computer",
            false,
        )),
        ModelReadiness::NotRequested if !load => {
            Some(("embed_not_loaded", "the search model is not loaded", false))
        }
        _ => Some(BUSY),
    }
}

struct Occupied;

impl Drop for Occupied {
    fn drop(&mut self) {
        EMBEDDING.store(false, Ordering::Release);
    }
}

/// Vectors for a resident client's texts. Never waits for the model: a model that is loading,
/// or already embedding, answers busy.
pub(crate) fn embed_for_client(
    texts: &[String],
    query: bool,
    load: bool,
) -> Result<(String, Vec<Vec<f32>>), EmbedRefusal> {
    if let Some(refused) = refusal(status().readiness, load) {
        if load && refused.2 {
            request();
        }
        return Err(refused);
    }
    let Some(embedder) = SERVING
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .upgrade()
    else {
        if load {
            request();
        }
        return Err(BUSY);
    };
    if embedder.calls.load(Ordering::Acquire) > 0 || EMBEDDING.swap(true, Ordering::AcqRel) {
        return Err(BUSY);
    }
    let _occupied = Occupied;
    let vectors = if query {
        texts
            .iter()
            .map(|text| embedder.try_embed_query(text))
            .collect()
    } else {
        let texts: Vec<&str> = texts.iter().map(String::as_str).collect();
        embedder.try_embed_batch(&texts)
    };
    match vectors {
        Ok(vectors) => Ok((embedder.pipeline_id.to_owned(), vectors)),
        Err(error) => {
            stderr_line!("[model] embedding failed: {error}");
            Err(("embed_failed", "the search model could not embed", true))
        }
    }
}

pub(crate) fn start(wake: Wake) -> Result<(), String> {
    if status().readiness != ModelReadiness::NotRequested {
        return Ok(());
    }
    REQUEST
        .set(wake.clone())
        .map_err(|_| "the search model loader is already running".to_owned())?;
    std::thread::Builder::new()
        .name("membrane-search-model".into())
        .spawn(move || run(&wake))
        .map(|_| ())
        .map_err(|error| format!("start the search model loader: {error}"))
}

fn run(wake: &Wake) {
    loop {
        while !wake.wait(BACKSTOP) {}
        if wake.is_closed() {
            return;
        }
        let (readiness, detail) = match load(wake) {
            Ok((unloaded, embedder)) => {
                hold_until_idle(wake, &unloaded, &embedder);
                continue;
            }
            Err(failure) => failure,
        };
        if wake.is_closed() {
            return;
        }
        stderr_line!("[model] {}: {detail}", readiness.code());
        publish(ModelStatus::new(readiness, Some(detail)));
        if !readiness.is_temporary() {
            return;
        }
        let pause = if matches!(readiness, ModelReadiness::InUse) {
            RETRY_IN_USE
        } else {
            RETRY_AFTER
        };
        let failed = Instant::now();
        while !wake.is_closed() && failed.elapsed() < pause {
            wake.wait(BACKSTOP);
        }
    }
}

fn hold_until_idle(wake: &Wake, unloaded: &MemoryStore, embedder: &Arc<ResidentEmbedder>) {
    while !wake.is_closed() {
        wake.wait(BACKSTOP);
        if idle_for() >= IDLE_UNLOAD
            && crate::service::release_resident_store(unloaded, || Arc::strong_count(embedder) > 2)
        {
            publish(ModelStatus::new(ModelReadiness::NotRequested, None));
            wake.wait(Duration::ZERO);
            stderr_line!("[model] unloaded after idle");
            return;
        }
    }
}

fn load(wake: &Wake) -> Result<(MemoryStore, Arc<ResidentEmbedder>), (ModelReadiness, String)> {
    publish(ModelStatus::new(ModelReadiness::Loading, None));
    let library = runtime_library().ok_or_else(|| {
        (
            ModelReadiness::RuntimeMissing,
            "the ONNX Runtime library is not in this install".to_owned(),
        )
    })?;
    let models = Store::new(models_root(), STORE_APP);
    let spec = manifest().map_err(|error| (ModelReadiness::FetchFailed, error))?;
    let (model_dir, mut downloaded) = shared_model(wake, &models, &spec)?;
    publish(ModelStatus::new(ModelReadiness::Loading, None));
    let mut lease = model_lease()?;
    let model = match open_model(model_dir, library.clone()) {
        Ok(model) => model,
        Err(failure) => {
            drop(lease);
            let Some(repaired) = repaired_model(wake, &models, &spec)? else {
                return Err(failure);
            };
            downloaded = true;
            lease = model_lease()?;
            open_model(repaired, library)?
        }
    };
    let pipeline_id = model.pipeline_id();
    if pipeline_id.starts_with("rkpipe1-unavailable") {
        return Err((ModelReadiness::VerifyFailed, pipeline_id));
    }
    let ready = ModelStatus {
        readiness: ModelReadiness::Ready,
        detail: None,
        model_id: Some(model.model_id().to_owned()),
        fingerprint: Some(pipeline_id.clone()),
        provider: Some(model.provider_used().to_owned()),
        downloaded: Some(downloaded),
    };
    let unloaded = crate::service::resident_store().ok_or_else(|| {
        (
            ModelReadiness::LoadFailed,
            "the resident memory store is not open".to_owned(),
        )
    })?;
    let embedder = Arc::new(ResidentEmbedder {
        model,
        pipeline_id: PIPELINE_ID.get_or_init(|| pipeline_id),
        _lease: lease,
        calls: AtomicUsize::new(0),
    });
    touch();
    let store = unloaded.with_embedder(embedder.clone());
    store
        .reindex()
        .map_err(|error| (ModelReadiness::LoadFailed, error))?;
    crate::service::replace_resident_store(store.clone());
    *SERVING.lock().unwrap_or_else(PoisonError::into_inner) = Arc::downgrade(&embedder);
    publish(ready);
    match store.reindex() {
        Ok((indexed, held)) => {
            stderr_line!("[model] ready; {held} memories indexed, {indexed} caught up");
        }
        Err(error) => stderr_line!("[model] ready; catching up on new memories failed: {error}"),
    }
    Ok((unloaded, embedder))
}

fn model_lease() -> Result<ModelLease, (ModelReadiness, String)> {
    ModelLease::try_acquire(FAMILY, APP)
        .map_err(|error| (ModelReadiness::LoadFailed, error))?
        .ok_or_else(|| {
            let holder = current_holder(FAMILY).map_or_else(
                || "another app has it loaded".to_owned(),
                |holder| format!("{} (pid {}) has it loaded", holder.app, holder.pid),
            );
            (ModelReadiness::InUse, holder)
        })
}

fn open_model(
    model_dir: PathBuf,
    library: PathBuf,
) -> Result<rightkit_embed::Embedder, (ModelReadiness, String)> {
    rightkit_embed::Embedder::load(
        EmbedderConfig::new(model_dir, library)
            .with_provider(ExecutionProvider::Cpu)
            .with_truncate_dim(DIMENSION),
    )
    .map_err(|error| {
        let readiness = match &error {
            EmbedError::MissingArtifact(_) => ModelReadiness::VerifyFailed,
            _ => ModelReadiness::LoadFailed,
        };
        (readiness, error.to_string())
    })
}

fn shared_model(
    wake: &Wake,
    store: &Store,
    spec: &ModelSpec,
) -> Result<(PathBuf, bool), (ModelReadiness, String)> {
    let found = match store.resolve(&spec.id) {
        Some(installed) => (installed.dir, false),
        None => fetch_model(wake, store, spec)?,
    };
    if let Err(error) = store.register_app(STORE_APP, &spec.id) {
        stderr_line!("[model] the shared model could not be marked as in use: {error}");
    }
    Ok(found)
}

fn repaired_model(
    wake: &Wake,
    store: &Store,
    spec: &ModelSpec,
) -> Result<Option<PathBuf>, (ModelReadiness, String)> {
    let Some(installed) = store.resolve(&spec.id) else {
        return Ok(None);
    };
    if store.verify(&spec.id, &installed.key, VerifyMode::Full) || REPAIRED.load(Ordering::Relaxed)
    {
        return Ok(None);
    }
    stderr_line!("[model] the shared model failed its checksum; downloading it again");
    let (dir, _) = fetch_model(wake, store, spec)?;
    REPAIRED.store(true, Ordering::Relaxed);
    Ok(Some(dir))
}

fn fetch_model(
    wake: &Wake,
    store: &Store,
    spec: &ModelSpec,
) -> Result<(PathBuf, bool), (ModelReadiness, String)> {
    let options = InstallOptions {
        require_pinned: true,
        ..InstallOptions::default()
    };
    let pause = options.pause.clone();
    let mut downloaded = false;
    store
        .install(spec, &options, |event| {
            if wake.is_closed() {
                pause.store(true, Ordering::Relaxed);
            }
            if matches!(event, Event::Progress { .. }) {
                downloaded = true;
                publish(ModelStatus::new(ModelReadiness::Downloading, None));
            }
        })
        .map_err(|error| {
            let readiness = if matches!(error.code, ErrorCode::Busy) {
                ModelReadiness::InUse
            } else {
                ModelReadiness::FetchFailed
            };
            (readiness, error.to_string())
        })?;
    let installed = store.resolve(&spec.id).ok_or_else(|| {
        (
            ModelReadiness::VerifyFailed,
            "the installed model did not pass its size check".to_owned(),
        )
    })?;
    Ok((installed.dir, downloaded))
}

fn provider_setting() -> Option<String> {
    crate::paths::host_env(PROVIDER_ENV)
        .ok()
        .filter(|value| !value.trim().is_empty())
        .map(|value| value.trim().to_ascii_lowercase())
}

fn manifest() -> Result<ModelSpec, String> {
    let catalog = embedding_gemma_q4_spec();
    let SpecSource::Files(remote) = catalog.source else {
        return Err("the search model has no file list".to_owned());
    };
    let files = remote
        .iter()
        .map(|file| {
            let url = file
                .url
                .ok_or_else(|| format!("{} has no download address", file.path))?;
            Ok(FileSpec {
                path: file.path.to_owned(),
                url: url.to_owned(),
                bytes: file.size,
                sha256: file.sha256.map(str::to_owned),
                ..FileSpec::default()
            })
        })
        .collect::<Result<Vec<_>, String>>()?;
    let revision = RevisionSpec {
        revision: catalog.version.to_owned(),
        files,
        ..RevisionSpec::default()
    };
    Ok(ModelSpec::new(catalog.id, vec![revision]))
}

#[cfg(windows)]
const RUNTIME_LIBRARY: [&str; 3] = ["resources", "runtime", "onnxruntime.dll"];

#[cfg(not(windows))]
const RUNTIME_LIBRARY: [&str; 2] = ["Frameworks", "libonnxruntime.dylib"];

fn runtime_library() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let folder = exe.parent()?;
    let found = folder
        .parent()
        .into_iter()
        .chain([folder])
        .map(|root| {
            RUNTIME_LIBRARY
                .iter()
                .fold(root.to_path_buf(), |path, part| path.join(part))
        })
        .find(|library| library.is_file());
    found
}

struct ResidentEmbedder {
    model: rightkit_embed::Embedder,
    pipeline_id: &'static str,
    _lease: ModelLease,
    calls: AtomicUsize,
}

struct Call<'a>(&'a AtomicUsize);

impl Drop for Call<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

impl ResidentEmbedder {
    fn call(&self) -> Call<'_> {
        self.calls.fetch_add(1, Ordering::AcqRel);
        Call(&self.calls)
    }

    fn vector_or_zero(&self, vector: Result<Vec<f32>, EmbedError>) -> Vec<f32> {
        vector.unwrap_or_else(|error| {
            stderr_line!("[model] embedding failed: {error}");
            vec![0.0; self.dim()]
        })
    }
}

impl Embedder for ResidentEmbedder {
    fn embed(&self, text: &str) -> Vec<f32> {
        let _call = self.call();
        let vector = self.vector_or_zero(self.model.embed(text));
        touch();
        vector
    }

    fn try_embed(&self, text: &str) -> Result<Vec<f32>, String> {
        let _call = self.call();
        let vector = self.model.embed(text).map_err(|error| error.to_string());
        touch();
        vector
    }

    fn try_embed_batch(&self, texts: &[&str]) -> Result<Vec<Vec<f32>>, String> {
        let _call = self.call();
        let vectors = self
            .model
            .embed_batch(texts.iter().copied())
            .map_err(|error| error.to_string());
        touch();
        vectors
    }

    fn embed_query(&self, text: &str) -> Vec<f32> {
        let _call = self.call();
        let vector = self.vector_or_zero(self.model.embed_query(text));
        touch();
        vector
    }

    fn try_embed_query(&self, text: &str) -> Result<Vec<f32>, String> {
        let _call = self.call();
        let vector = self
            .model
            .embed_query(text)
            .map_err(|error| error.to_string());
        touch();
        vector
    }

    fn dim(&self) -> usize {
        self.model.dimension()
    }

    fn model_id(&self) -> &'static str {
        self.pipeline_id
    }

    fn execution_provider(&self) -> Option<EmbedProviderReport> {
        Some(EmbedProviderReport {
            requested: "cpu".to_owned(),
            used: self.model.provider_used().to_owned(),
            device: None,
            fallback_reason: self.model.fallback_reason().map(str::to_owned),
            dml_probe_ms: None,
            cpu_probe_ms: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_client_is_told_at_once_and_an_unloaded_model_loads_only_when_allowed() {
        let code = |readiness, load| refusal(readiness, load).map(|refused| refused.0);
        assert_eq!(code(ModelReadiness::Ready, false), None);
        assert_eq!(code(ModelReadiness::Loading, true), Some("embed_busy"));
        assert_eq!(code(ModelReadiness::NotRequested, true), Some("embed_busy"));
        assert_eq!(
            code(ModelReadiness::NotRequested, false),
            Some("embed_not_loaded")
        );
        assert_eq!(code(ModelReadiness::Off, true), Some("embed_unavailable"));
    }
}
