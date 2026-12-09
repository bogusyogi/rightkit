//! Entitled promoted-artifact delivery. Blocking API: call from a worker thread.
//! Trust comes from an app-pinned public key, never the resolve response.

use crate::{Event, FileSpec, InstallOptions, InstallOutcome, ModelSpec, RevisionSpec, Store};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use ed25519_dalek::{Signature, VerifyingKey};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    fmt, fs,
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use url::Url;

pub const RUNTIME_ARTIFACT_TRUSTED_KEY_ID: &str = "rightkit-runtime-artifacts-2026-07";
/// The Membrane payload's artifact kind, and its shared-runtime kind:
/// `<suite>/tools/membrane-runtime/current`.
pub const MEMBRANE_RUNTIME_KIND: &str = "membrane-runtime";
/// Kinds that are executable code. Only these install as a shared runtime
/// ([`RuntimeArtifactClient::install_shared_runtime`]).
const EXECUTABLE_KINDS: &[&str] = &["ort-runtime", "media-runtime", MEMBRANE_RUNTIME_KIND];
/// The shared skill library's artifact kind, and its folder: `<suite>/tools/skill-library/current`.
pub const SKILL_LIBRARY_KIND: &str = "skill-library";
/// Kinds that are a folder of files nobody executes. Only these install with
/// [`RuntimeArtifactClient::install_shared_tree`].
const TREE_KINDS: &[&str] = &[SKILL_LIBRARY_KIND];
/// File name, inside an installed shared runtime's folder, of the signed envelope it was
/// installed from. [`read_installed_envelope`] reads it back.
pub const INSTALLED_ENVELOPE_FILE: &str = "runtime-artifact.json";
const APPS: &[&str] = &[
    "viewright",
    "heardright",
    "mailright",
    "scraperight",
    "coderight",
    "screenright",
    "genright",
    "voiceright",
    "pulse",
];
const KINDS: &[&str] = &[
    "asr-model",
    "tts-model",
    "ocr-model",
    "ort-runtime",
    "media-runtime",
    "membrane-runtime",
    "skill-library",
    "tokenizer",
    "preprocessing",
];

#[derive(Debug)]
pub enum RuntimeArtifactError {
    NotEntitled,
    ExpiredToken,
    SignatureMismatch,
    DigestMismatch,
    SizeMismatch,
    Network,
    InvalidManifest,
    NotFound,
    /// An executable was refused before activation: its OS code signature did not verify, no
    /// signature check was supplied on a platform that has one, or (with no OS code signature)
    /// the signed manifest does not record the executable itself.
    Untrusted(String),
    Store(crate::Error),
}
impl fmt::Display for RuntimeArtifactError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Store(e) => write!(f, "model store: {e}"),
            Self::Untrusted(why) => write!(f, "Untrusted: {why}"),
            _ => write!(f, "{self:?}"),
        }
    }
}
impl std::error::Error for RuntimeArtifactError {}
pub type Result<T> = std::result::Result<T, RuntimeArtifactError>;

macro_rules! wire_type {
    ($name:ident { $($field:ident : $ty:ty),* $(,)? }) => {
        #[derive(Debug, Clone, Serialize, Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        pub struct $name { $(pub $field: $ty),* }
    };
}
wire_type!(RuntimeArtifactTarget {
    os: String,
    arch: String
});
wire_type!(ArtifactEntitlement {
    app_key: String,
    tier: String
});
wire_type!(ArtifactDistribution { delivery: String, bucket: Option<String> });
wire_type!(ArtifactObject { r2_key: Option<String>, filename: String, sha256: String, size_bytes: u64 });
wire_type!(ArtifactVersions {
    runtime: String,
    model: String,
    tokenizer: String,
    preprocessing: String,
    license: String,
    provenance: String
});
wire_type!(ArtifactProvenance {
    source: String,
    source_revision: String,
    license_id: String,
    notice_sha256: String
});
wire_type!(ArtifactPromotion {
    authority_app_key: String,
    promotion_id: String,
    promoted_at: String,
    evidence_sha256: String
});
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RuntimeArtifactManifest {
    pub schema: u32,
    pub artifact_kind: String,
    pub entitlement: ArtifactEntitlement,
    pub distribution: ArtifactDistribution,
    pub target: RuntimeArtifactTarget,
    #[serde(
        default,
        deserialize_with = "deserialize_artifact_id",
        skip_serializing_if = "Option::is_none"
    )]
    pub artifact_id: Option<String>,
    pub object: ArtifactObject,
    pub pointer_key: Option<String>,
    pub versions: ArtifactVersions,
    pub provenance: ArtifactProvenance,
    pub promotion: ArtifactPromotion,
}
wire_type!(ArtifactSignature {
    algorithm: String,
    key_id: String,
    value: String
});
wire_type!(RuntimeArtifactEnvelope {
    manifest: RuntimeArtifactManifest,
    signature: ArtifactSignature
});

impl RuntimeArtifactTarget {
    pub fn new(os: &str, arch: &str) -> Self {
        Self {
            os: os.into(),
            arch: arch.into(),
        }
    }
    pub fn current() -> Self {
        Self::new(
            if cfg!(target_os = "macos") {
                "darwin"
            } else {
                std::env::consts::OS
            },
            std::env::consts::ARCH,
        )
    }
    fn valid(&self) -> bool {
        ["darwin", "windows", "linux", "ios", "any"].contains(&self.os.as_str())
            && ["x86_64", "aarch64", "universal", "any"].contains(&self.arch.as_str())
            && (self.os == "any") == (self.arch == "any")
    }
    fn matches(&self, requested: &Self) -> bool {
        (self.os == "any" && self.arch == "any")
            || (self.os == requested.os && self.arch == requested.arch)
    }
}

/// Private grant fields prevent substitution after verification. Debug omits URL.
pub struct ResolvedRuntimeArtifact {
    envelope: RuntimeArtifactEnvelope,
    download_url: String,
    expires_at: u64,
}
impl fmt::Debug for ResolvedRuntimeArtifact {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ResolvedRuntimeArtifact")
            .field("envelope", &self.envelope)
            .field("expires_at", &self.expires_at)
            .finish_non_exhaustive()
    }
}
impl ResolvedRuntimeArtifact {
    pub fn envelope(&self) -> &RuntimeArtifactEnvelope {
        &self.envelope
    }
    /// Sensitive short-lived capability; do not log or persist.
    pub fn download_url(&self) -> &str {
        &self.download_url
    }
    pub fn expires_at(&self) -> u64 {
        self.expires_at
    }
}

pub struct RuntimeArtifactClient {
    base: Url,
    key: VerifyingKey,
    agent: ureq::Agent,
}
impl RuntimeArtifactClient {
    /// Pin the public key corresponding to RUNTIME_ARTIFACT_TRUSTED_KEY_ID.
    /// HTTPS required except loopback HTTP for deterministic tests.
    pub fn new(base: &str, public_key: [u8; 32]) -> Result<Self> {
        let mut base = secure_url(base)?;
        if base.query().is_some() || base.fragment().is_some() {
            return Err(RuntimeArtifactError::InvalidManifest);
        }
        base.set_path(&format!("{}/", base.path().trim_end_matches('/')));
        let key = VerifyingKey::from_bytes(&public_key)
            .map_err(|_| RuntimeArtifactError::SignatureMismatch)?;
        let agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(30)))
            .max_redirects(0)
            .http_status_as_error(false)
            .build()
            .into();
        Ok(Self { base, key, agent })
    }

    /// Resolve an artifact ID, current promotion row ID or exact manifest pointer key.
    /// Pass `signedToken` from activate/refresh, not `activationToken`.
    pub fn resolve(
        &self,
        app_key: &str,
        artifact: &str,
        license_token: &str,
        target: &RuntimeArtifactTarget,
    ) -> Result<ResolvedRuntimeArtifact> {
        self.resolve_inner(app_key, artifact, license_token, target, false)
    }

    fn resolve_inner(
        &self,
        app_key: &str,
        artifact: &str,
        license_token: &str,
        target: &RuntimeArtifactTarget,
        explicit_artifact_id: bool,
    ) -> Result<ResolvedRuntimeArtifact> {
        if !APPS.contains(&app_key)
            || artifact.trim().is_empty()
            || !target.valid()
            || target.os == "any"
        {
            return Err(RuntimeArtifactError::InvalidManifest);
        }
        let endpoint = self
            .base
            .join(&format!("v1/apps/{app_key}/runtime-artifacts/resolve"))
            .map_err(|_| RuntimeArtifactError::InvalidManifest)?;
        let body_value = if explicit_artifact_id {
            serde_json::json!({"artifactId": artifact, "target": target})
        } else {
            serde_json::json!({"artifact": artifact, "target": target})
        };
        let body = serde_json::to_string(&body_value)
            .map_err(|_| RuntimeArtifactError::InvalidManifest)?;
        let mut response = self
            .agent
            .post(endpoint.as_str())
            .header("Content-Type", "application/json")
            .header("Authorization", format!("Bearer {license_token}"))
            .send(body.as_bytes())
            .map_err(|_| RuntimeArtifactError::Network)?;
        let status = response.status().as_u16();
        let body = response
            .body_mut()
            .with_config()
            .limit(1_048_576)
            .read_to_string()
            .map_err(|_| RuntimeArtifactError::Network)?;
        let value: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
        if status != 200 {
            return Err(match value.pointer("/error/code").and_then(Value::as_str) {
                Some("TOKEN_EXPIRED") => RuntimeArtifactError::ExpiredToken,
                _ if status == 401 || status == 403 => RuntimeArtifactError::NotEntitled,
                _ if status == 404 => RuntimeArtifactError::NotFound,
                _ => RuntimeArtifactError::Network,
            });
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        struct Resolution {
            envelope: Value,
            download_url: String,
            expires_at: u64,
        }
        let result: Resolution =
            serde_json::from_value(value).map_err(|_| RuntimeArtifactError::InvalidManifest)?;
        let envelope = self.verify_envelope(&result.envelope)?;
        let m = &envelope.manifest;
        let selector_is_artifact_id = explicit_artifact_id
            || (!artifact.contains('/')
                && artifact_id_valid(artifact)
                && !looks_like_uuid(artifact));
        if m.entitlement.app_key != app_key
            || !m.target.matches(target)
            || m.distribution.delivery != "private-r2"
            || m.entitlement.tier != "pro"
            || m.promotion.authority_app_key != app_key
            || (artifact.contains('/') && m.pointer_key.as_deref() != Some(artifact))
            || (selector_is_artifact_id && m.artifact_id.as_deref() != Some(artifact))
        {
            return Err(RuntimeArtifactError::InvalidManifest);
        }
        secure_url(&result.download_url)?;
        let now = unix_now();
        if result.expires_at <= now {
            return Err(RuntimeArtifactError::ExpiredToken);
        }
        if result.expires_at > now + 300 {
            return Err(RuntimeArtifactError::InvalidManifest);
        }
        Ok(ResolvedRuntimeArtifact {
            envelope,
            download_url: result.download_url,
            expires_at: result.expires_at,
        })
    }

    /// Resolve a safe artifact ID for an app and concrete target.
    pub fn resolve_by_artifact_id(
        &self,
        app_key: &str,
        artifact_id: &str,
        license_token: &str,
        target: &RuntimeArtifactTarget,
    ) -> Result<ResolvedRuntimeArtifact> {
        if !artifact_id_valid(artifact_id) {
            return Err(RuntimeArtifactError::InvalidManifest);
        }
        self.resolve_inner(app_key, artifact_id, license_token, target, true)
    }

    /// Resolve a `public-r2` artifact with no licence: anyone may download it (orthic#27 P3).
    /// `public_base` is the public bucket's HTTPS origin. The stable pointer
    /// `<app>/runtime-artifacts/<kind>[/<artifact id>]/<os>/<arch>/current/manifest.json` is
    /// fetched from it (an exact target first, then `any/any`), and the signed envelope it
    /// holds is verified against the pinned key exactly as a licensed resolve is. Nothing the
    /// bucket says is trusted beyond that signature: the manifest must be the public lane's,
    /// for this app, kind, artifact id and target, and must name the pointer that was asked
    /// for. No token is sent and none is needed for the object, so the result does not expire.
    ///
    /// The signature proves the manifest was promoted, not that it is the newest one: a
    /// replayed pointer yields an older promoted artifact, never an unsigned one.
    pub fn resolve_public(
        &self,
        public_base: &str,
        app_key: &str,
        artifact_kind: &str,
        artifact_id: Option<&str>,
        target: &RuntimeArtifactTarget,
    ) -> Result<ResolvedRuntimeArtifact> {
        if !APPS.contains(&app_key)
            || !KINDS.contains(&artifact_kind)
            || artifact_id.is_some_and(|id| !artifact_id_valid(id))
            || !target.valid()
            || target.os == "any"
        {
            return Err(RuntimeArtifactError::InvalidManifest);
        }
        let mut base = secure_url(public_base)?;
        if base.query().is_some() || base.fragment().is_some() {
            return Err(RuntimeArtifactError::InvalidManifest);
        }
        base.set_path(&format!("{}/", base.path().trim_end_matches('/')));
        let any = RuntimeArtifactTarget::new("any", "any");
        let mut last = RuntimeArtifactError::NotFound;
        for slot in [target, &any] {
            let pointer = pointer_key(app_key, artifact_kind, artifact_id, slot);
            let url = base
                .join(&pointer)
                .map_err(|_| RuntimeArtifactError::InvalidManifest)?;
            let mut response = self
                .agent
                .get(url.as_str())
                .call()
                .map_err(|_| RuntimeArtifactError::Network)?;
            match response.status().as_u16() {
                200 => {}
                403 | 404 => {
                    last = RuntimeArtifactError::NotFound;
                    continue;
                }
                _ => return Err(RuntimeArtifactError::Network),
            }
            let body = response
                .body_mut()
                .with_config()
                .limit(1_048_576)
                .read_to_string()
                .map_err(|_| RuntimeArtifactError::Network)?;
            let value: Value =
                serde_json::from_str(&body).map_err(|_| RuntimeArtifactError::InvalidManifest)?;
            let envelope = self.verify_envelope(&value)?;
            let m = &envelope.manifest;
            if m.distribution.delivery != "public-r2"
                || m.entitlement.tier != "public"
                || m.entitlement.app_key != app_key
                || m.promotion.authority_app_key != app_key
                || m.artifact_kind != artifact_kind
                || m.artifact_id.as_deref() != artifact_id
                || m.target.os != slot.os
                || m.target.arch != slot.arch
                || m.pointer_key.as_deref() != Some(pointer.as_str())
            {
                return Err(RuntimeArtifactError::InvalidManifest);
            }
            let object = m
                .object
                .r2_key
                .as_deref()
                .ok_or(RuntimeArtifactError::InvalidManifest)?;
            let download_url = base
                .join(object)
                .map_err(|_| RuntimeArtifactError::InvalidManifest)?;
            return Ok(ResolvedRuntimeArtifact {
                envelope,
                download_url: download_url.into(),
                expires_at: u64::MAX,
            });
        }
        Err(last)
    }

    /// Mirror JS canonical sorted-key Ed25519 envelope verification.
    pub fn verify_envelope(&self, value: &Value) -> Result<RuntimeArtifactEnvelope> {
        verify_envelope_with(&self.key, value)
    }

    /// Download pinned raw bytes into a revisioned model store. Reuses its
    /// cross-process lock, Range recovery, size/hash checks & atomic activation.
    /// Resolve again after grant expiry; same digest resumes existing partials.
    pub fn install(
        &self,
        resolved: &ResolvedRuntimeArtifact,
        store: &Store,
        model_id: &str,
        options: &InstallOptions,
        sink: impl FnMut(Event),
    ) -> Result<InstallOutcome> {
        if resolved.expires_at <= unix_now() {
            return Err(RuntimeArtifactError::ExpiredToken);
        }
        let verified = self.verify_envelope(
            &serde_json::to_value(&resolved.envelope)
                .map_err(|_| RuntimeArtifactError::InvalidManifest)?,
        )?;
        let m = &verified.manifest;
        let spec = ModelSpec::new(
            model_id,
            vec![RevisionSpec {
                revision: m.object.sha256.clone(),
                files: vec![FileSpec {
                    path: m.object.filename.clone(),
                    url: resolved.download_url.clone(),
                    bytes: Some(m.object.size_bytes),
                    sha256: Some(m.object.sha256.clone()),
                    ..Default::default()
                }],
                ..Default::default()
            }],
        );
        let mut options = options.clone();
        options.revision = Some(m.object.sha256.clone());
        options.quant = None;
        options.authorization = None;
        options.max_download_redirects = 0;
        options.require_pinned = true;
        options.resume_identity = m.object.r2_key.clone();
        store
            .install(&spec, &options, sink)
            .map_err(|e| match e.code {
                crate::ErrorCode::HashMismatch => RuntimeArtifactError::DigestMismatch,
                crate::ErrorCode::SizeMismatch => RuntimeArtifactError::SizeMismatch,
                crate::ErrorCode::Download if resolved.expires_at <= unix_now() => {
                    RuntimeArtifactError::ExpiredToken
                }
                crate::ErrorCode::Download if e.message.contains("authorization rejected") => {
                    RuntimeArtifactError::NotEntitled
                }
                crate::ErrorCode::Download => RuntimeArtifactError::Network,
                _ => RuntimeArtifactError::Store(e),
            })
    }

    /// Install a resolved executable artifact as the suite's shared runtime of its kind and
    /// activate it at `<tools root>/<kind>/current` (Route A of Pulse's
    /// `membrane-delivery-proposal.md`). Returns that folder.
    ///
    /// In order, and nothing runs or is loaded before the last step:
    /// 1. The object is downloaded and checked against the signed manifest's SHA-256 and size
    ///    ([`Self::install`], into `store` under the kind's name).
    /// 2. `files` are laid out in a staging folder: the object itself when it is the one file,
    ///    else each file as a member of the object (zip or tar). The signed envelope is written
    ///    beside them as [`INSTALLED_ENVELOPE_FILE`].
    /// 3. On POSIX every file marked `executable` gets mode `0o755`; the rest get `0o644`.
    /// 4. Every `executable` file is checked before activation. Windows and macOS: by
    ///    `os_signature` (Authenticode chain and publisher; Developer ID team), which the caller
    ///    supplies because this crate links neither. It is required there: `None` is refused.
    ///    A platform with no OS code signature (Linux): the object must be the executable
    ///    itself, so that the signed manifest's SHA-256 is the executable's, which is the rule
    ///    the Membrane locator re-checks on every use. An archive is refused there.
    /// 5. The staging folder becomes `<tools root>/<kind>/<version>` (a version is immutable: an
    ///    existing one must hold the same envelope), is activated in place
    ///    ([`Store::activate_shared_runtime`]), and `app` is registered as using it.
    pub fn install_shared_runtime(
        &self,
        resolved: &ResolvedRuntimeArtifact,
        store: &Store,
        install: &SharedRuntimeInstall<'_>,
        options: &InstallOptions,
        sink: impl FnMut(Event),
    ) -> Result<PathBuf> {
        let m = &resolved.envelope.manifest;
        let kind = m.artifact_kind.clone();
        if !EXECUTABLE_KINDS.contains(&kind.as_str())
            || install.files.is_empty()
            || !install.files.iter().any(|file| file.executable)
            || !m.target.matches(&RuntimeArtifactTarget::current())
        {
            return Err(RuntimeArtifactError::InvalidManifest);
        }
        let signature_platform = cfg!(any(windows, target_os = "macos"));
        let raw = install.files.len() == 1 && install.files[0].path == m.object.filename;
        if signature_platform && install.os_signature.is_none() {
            return Err(RuntimeArtifactError::Untrusted(
                "no OS code-signature check was supplied".into(),
            ));
        }
        if !signature_platform && !raw {
            return Err(RuntimeArtifactError::Untrusted(
                "this platform has no OS code signature, so the signed manifest must record the \
                 executable itself, not an archive"
                    .into(),
            ));
        }
        let (kind, version) = crate::suite::paths::parse_shared_runtime(&kind, install.version)
            .map_err(RuntimeArtifactError::Store)?;
        let outcome = self.install(resolved, store, &kind, options, sink)?;
        let object = outcome.dir.join(&m.object.filename);

        let io = |path: &Path, e: std::io::Error| {
            RuntimeArtifactError::Store(crate::Error::io(path.display(), e))
        };
        let kind_dir = store.tools_root().join(&kind);
        let version_dir = kind_dir.join(&version);
        let staging = kind_dir.join(format!(".{version}.staging-{}", std::process::id()));
        let envelope_text = serde_json::to_string(&resolved.envelope)
            .map_err(|_| RuntimeArtifactError::InvalidManifest)?;
        let staged = (|| -> Result<()> {
            if fs::symlink_metadata(&staging).is_ok() {
                fs::remove_dir_all(&staging).map_err(|e| io(&staging, e))?;
            }
            fs::create_dir_all(&staging).map_err(|e| io(&staging, e))?;
            for file in install.files {
                let dest = staging.join(safe_member(file.path)?);
                if raw {
                    fs::copy(&object, &dest).map_err(|e| io(&dest, e))?;
                } else {
                    crate::archive::extract_member(&object, file.path, &dest)
                        .map_err(RuntimeArtifactError::Store)?;
                }
                set_mode(&dest, file.executable).map_err(|e| io(&dest, e))?;
            }
            let envelope_path = staging.join(INSTALLED_ENVELOPE_FILE);
            fs::write(&envelope_path, format!("{envelope_text}\n"))
                .map_err(|e| io(&envelope_path, e))?;
            set_mode(&envelope_path, false).map_err(|e| io(&envelope_path, e))?;
            for file in install.files.iter().filter(|file| file.executable) {
                let path = staging.join(file.path);
                match install.os_signature {
                    Some(check) if signature_platform => {
                        check(&path).map_err(RuntimeArtifactError::Untrusted)?;
                    }
                    _ => {
                        // No OS code signature: the staged executable must be the signed object.
                        let digest = crate::hash::sha256_file(&path)
                            .map_err(|e| RuntimeArtifactError::Untrusted(e.to_string()))?;
                        if digest != m.object.sha256 {
                            return Err(RuntimeArtifactError::DigestMismatch);
                        }
                    }
                }
            }
            if fs::symlink_metadata(&version_dir).is_ok() {
                // A version is immutable. The same artifact again is a no-op; another artifact
                // under the same version is refused, never written over.
                let held = fs::read_to_string(version_dir.join(INSTALLED_ENVELOPE_FILE))
                    .unwrap_or_default();
                if held.trim() != envelope_text {
                    return Err(RuntimeArtifactError::Store(crate::Error::new(
                        crate::ErrorCode::Conflict,
                        format!("shared runtime {kind}@{version} already holds another artifact"),
                    )));
                }
                fs::remove_dir_all(&staging).map_err(|e| io(&staging, e))
            } else {
                fs::rename(&staging, &version_dir).map_err(|e| io(&version_dir, e))
            }
        })();
        if let Err(error) = staged {
            let _ = fs::remove_dir_all(&staging);
            return Err(error);
        }
        let current = store
            .activate_shared_runtime(&kind, &version)
            .map_err(RuntimeArtifactError::Store)?;
        store
            .register_shared(install.app, &kind, &version)
            .map_err(RuntimeArtifactError::Store)?;
        Ok(current)
    }

    /// Install a resolved tree artifact (a folder of files that are never executed, such as the
    /// skill library) as the suite's one shared copy of its kind and activate it at
    /// `<tools root>/<kind>/current`. Returns that folder.
    ///
    /// The object is a tar (gzip or plain) whose members all live under the one top-level
    /// folder `wrapper`. It is downloaded and checked against the signed manifest's SHA-256 and
    /// size, so the signature covers every member. It is unpacked into a staging folder as
    /// `<wrapper>/...`, with the archive module's path-escape and member-type checks, and the
    /// signed envelope is written beside it as [`INSTALLED_ENVELOPE_FILE`]. No file gets the
    /// exec bit. A version is immutable: the same artifact again is a no-op, another artifact
    /// under the same version is refused. `app` is registered as using it.
    pub fn install_shared_tree(
        &self,
        resolved: &ResolvedRuntimeArtifact,
        store: &Store,
        install: &SharedTreeInstall<'_>,
        options: &InstallOptions,
        sink: impl FnMut(Event),
    ) -> Result<PathBuf> {
        let m = &resolved.envelope.manifest;
        if !TREE_KINDS.contains(&m.artifact_kind.as_str())
            || !m.target.matches(&RuntimeArtifactTarget::current())
        {
            return Err(RuntimeArtifactError::InvalidManifest);
        }
        let wrapper = safe_member(install.wrapper)?;
        if wrapper.components().count() != 1 {
            return Err(RuntimeArtifactError::InvalidManifest);
        }
        let (kind, version) =
            crate::suite::paths::parse_shared_runtime(&m.artifact_kind, install.version)
                .map_err(RuntimeArtifactError::Store)?;
        let outcome = self.install(resolved, store, &kind, options, sink)?;
        let object = outcome.dir.join(&m.object.filename);

        let io = |path: &Path, e: std::io::Error| {
            RuntimeArtifactError::Store(crate::Error::io(path.display(), e))
        };
        let kind_dir = store.tools_root().join(&kind);
        let version_dir = kind_dir.join(&version);
        let staging = kind_dir.join(format!(".{version}.staging-{}", std::process::id()));
        let envelope_text = serde_json::to_string(&resolved.envelope)
            .map_err(|_| RuntimeArtifactError::InvalidManifest)?;
        let staged = (|| -> Result<()> {
            if fs::symlink_metadata(&staging).is_ok() {
                fs::remove_dir_all(&staging).map_err(|e| io(&staging, e))?;
            }
            fs::create_dir_all(&staging).map_err(|e| io(&staging, e))?;
            crate::archive::unpack_wrapped_expecting(
                &object,
                &staging.join(&wrapper),
                install.wrapper,
            )
            .map_err(RuntimeArtifactError::Store)?;
            plain_files(&staging.join(&wrapper)).map_err(|e| io(&staging, e))?;
            let envelope_path = staging.join(INSTALLED_ENVELOPE_FILE);
            fs::write(&envelope_path, format!("{envelope_text}\n"))
                .map_err(|e| io(&envelope_path, e))?;
            set_mode(&envelope_path, false).map_err(|e| io(&envelope_path, e))?;
            if fs::symlink_metadata(&version_dir).is_ok() {
                let held = fs::read_to_string(version_dir.join(INSTALLED_ENVELOPE_FILE))
                    .unwrap_or_default();
                if held.trim() != envelope_text {
                    return Err(RuntimeArtifactError::Store(crate::Error::new(
                        crate::ErrorCode::Conflict,
                        format!("shared {kind}@{version} already holds another artifact"),
                    )));
                }
                fs::remove_dir_all(&staging).map_err(|e| io(&staging, e))
            } else {
                fs::rename(&staging, &version_dir).map_err(|e| io(&version_dir, e))
            }
        })();
        if let Err(error) = staged {
            let _ = fs::remove_dir_all(&staging);
            return Err(error);
        }
        let current = store
            .activate_shared_runtime(&kind, &version)
            .map_err(RuntimeArtifactError::Store)?;
        store
            .register_shared(install.app, &kind, &version)
            .map_err(RuntimeArtifactError::Store)?;
        Ok(current)
    }
}

/// What [`RuntimeArtifactClient::install_shared_tree`] installs.
#[derive(Debug, Clone, Copy)]
pub struct SharedTreeInstall<'a> {
    /// The version folder name: `<tools root>/<kind>/<version>`.
    pub version: &'a str,
    /// The app to record as using it ([`Store::register_shared`]).
    pub app: &'a str,
    /// The archive's one top-level folder, kept as the folder's name under the version.
    pub wrapper: &'a str,
}

/// One file of a shared runtime.
#[derive(Debug, Clone, Copy)]
pub struct RuntimeFile<'a> {
    /// Path inside the runtime folder, with `/` separators. For an archive it is also the
    /// member's path in the archive.
    pub path: &'a str,
    /// An executable or a library that is loaded as code: it gets the exec bit on POSIX and is
    /// checked before activation.
    pub executable: bool,
}

/// A caller's OS code-signature check of one staged file: `Ok` only when the file is signed by
/// the suite's identity.
pub type OsSignatureCheck<'a> = &'a dyn Fn(&Path) -> std::result::Result<(), String>;

/// What [`RuntimeArtifactClient::install_shared_runtime`] installs.
pub struct SharedRuntimeInstall<'a> {
    /// The version folder name: `<tools root>/<kind>/<version>`.
    pub version: &'a str,
    /// The app to record as using it ([`Store::register_shared`]).
    pub app: &'a str,
    /// The files of the runtime. At least one is executable.
    pub files: &'a [RuntimeFile<'a>],
    /// Required on Windows and macOS; not called on a platform with no OS code signature.
    pub os_signature: Option<OsSignatureCheck<'a>>,
}

/// What a signed envelope records about one installed file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstalledArtifact {
    /// Lowercase hex SHA-256 of the file.
    pub sha256: String,
    /// Its length in bytes.
    pub size: u64,
    /// The manifest's runtime version.
    pub version: String,
}

/// Read back the signed envelope an installed shared runtime carries
/// ([`INSTALLED_ENVELOPE_FILE`] in `folder`) and verify it offline against the pinned key.
/// `Ok` only when the signature holds and the manifest names `artifact_kind`, this machine's
/// target, and `file_name` as its object. The caller then compares the record with the file on
/// disk. This is the artifact check of a platform with no OS code signature: the Membrane
/// locator (`rightkit-memory-client`) calls it through the host on every verification.
pub fn read_installed_envelope(
    folder: &Path,
    public_key: [u8; 32],
    artifact_kind: &str,
    file_name: &str,
) -> Result<InstalledArtifact> {
    let key = VerifyingKey::from_bytes(&public_key)
        .map_err(|_| RuntimeArtifactError::SignatureMismatch)?;
    let path = folder.join(INSTALLED_ENVELOPE_FILE);
    let meta = fs::symlink_metadata(&path).map_err(|_| RuntimeArtifactError::NotFound)?;
    if !meta.file_type().is_file() || meta.len() > 1_048_576 {
        return Err(RuntimeArtifactError::InvalidManifest);
    }
    let text = fs::read_to_string(&path).map_err(|_| RuntimeArtifactError::InvalidManifest)?;
    let value: Value =
        serde_json::from_str(&text).map_err(|_| RuntimeArtifactError::InvalidManifest)?;
    let envelope = verify_envelope_with(&key, &value)?;
    let m = envelope.manifest;
    if m.artifact_kind != artifact_kind
        || !m.target.matches(&RuntimeArtifactTarget::current())
        || m.object.filename != file_name
    {
        return Err(RuntimeArtifactError::InvalidManifest);
    }
    Ok(InstalledArtifact {
        sha256: m.object.sha256,
        size: m.object.size_bytes,
        version: m.versions.runtime,
    })
}

/// A runtime file's path: relative, `/`-separated, no empty, `.` or `..` segment, and never the
/// envelope's own name.
fn safe_member(path: &str) -> Result<PathBuf> {
    let ok = !path.is_empty()
        && path != INSTALLED_ENVELOPE_FILE
        && !path.contains(['\\', ':', '\0'])
        && path
            .split('/')
            .all(|segment| !segment.is_empty() && segment != "." && segment != "..");
    if ok {
        Ok(path.split('/').collect())
    } else {
        Err(RuntimeArtifactError::InvalidManifest)
    }
}

/// Gives every file below `dir` the plain-file mode: an archive's exec bits are not kept.
fn plain_files(dir: &Path) -> std::io::Result<()> {
    let mut pending = vec![dir.to_path_buf()];
    while let Some(current) = pending.pop() {
        for entry in fs::read_dir(&current)? {
            let entry = entry?;
            let kind = entry.file_type()?;
            if kind.is_dir() {
                pending.push(entry.path());
            } else if kind.is_file() {
                set_mode(&entry.path(), false)?;
            }
        }
    }
    Ok(())
}

#[cfg(unix)]
fn set_mode(path: &Path, executable: bool) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let mode = if executable { 0o755 } else { 0o644 };
    fs::set_permissions(path, fs::Permissions::from_mode(mode))
}

#[cfg(not(unix))]
fn set_mode(_: &Path, _: bool) -> std::io::Result<()> {
    Ok(())
}

fn pointer_key(
    app_key: &str,
    artifact_kind: &str,
    artifact_id: Option<&str>,
    target: &RuntimeArtifactTarget,
) -> String {
    match artifact_id {
        Some(id) => format!(
            "{app_key}/runtime-artifacts/{artifact_kind}/{id}/{}/{}/current/manifest.json",
            target.os, target.arch
        ),
        None => format!(
            "{app_key}/runtime-artifacts/{artifact_kind}/{}/{}/current/manifest.json",
            target.os, target.arch
        ),
    }
}

/// Canonical sorted-key Ed25519 envelope verification against one pinned key.
fn verify_envelope_with(key: &VerifyingKey, value: &Value) -> Result<RuntimeArtifactEnvelope> {
    match value.pointer("/manifest/artifactId") {
        Some(Value::String(id)) if artifact_id_valid(id) => {}
        Some(_) => return Err(RuntimeArtifactError::InvalidManifest),
        None => {}
    }
    if value.pointer("/manifest/pointerKey").is_none()
        || value.pointer("/manifest/object/r2Key").is_none()
        || value.pointer("/manifest/distribution/bucket").is_none()
    {
        return Err(RuntimeArtifactError::InvalidManifest);
    }
    let envelope: RuntimeArtifactEnvelope =
        serde_json::from_value(value.clone()).map_err(|_| RuntimeArtifactError::InvalidManifest)?;
    validate_manifest(&envelope.manifest)?;
    let s = &envelope.signature;
    if s.algorithm != "Ed25519" || s.key_id != RUNTIME_ARTIFACT_TRUSTED_KEY_ID {
        return Err(RuntimeArtifactError::SignatureMismatch);
    }
    let bytes = URL_SAFE_NO_PAD
        .decode(&s.value)
        .map_err(|_| RuntimeArtifactError::SignatureMismatch)?;
    let signature =
        Signature::from_slice(&bytes).map_err(|_| RuntimeArtifactError::SignatureMismatch)?;
    // Verify original JSON values: absent fields & numeric coercions cannot
    // be silently rewritten into a different signed manifest.
    let canonical = canonical_json(&value["manifest"])?;
    key.verify_strict(canonical.as_bytes(), &signature)
        .map_err(|_| RuntimeArtifactError::SignatureMismatch)?;
    Ok(envelope)
}

/// Buckets a `private-r2` manifest may name: current first, then legacy.
const PRIVATE_R2_BUCKETS: &[&str] = &["rightsites-updates", "rightapps-updates"];
/// Buckets a `public-r2` manifest may name: current first, then legacy.
const PUBLIC_R2_BUCKETS: &[&str] = &["rightsites-downloads", "rightapps-downloads"];

fn validate_manifest(m: &RuntimeArtifactManifest) -> Result<()> {
    let fail = || RuntimeArtifactError::InvalidManifest;
    if m.schema != 1
        || !APPS.contains(&m.entitlement.app_key.as_str())
        || !APPS.contains(&m.promotion.authority_app_key.as_str())
        || !KINDS.contains(&m.artifact_kind.as_str())
        || !m.target.valid()
    {
        return Err(fail());
    }
    // The manifest names the real bucket its objects live in (no label/upload
    // split). Each lane admits the current `rightsites-*` bucket and the legacy
    // `rightapps-*` one that shipped clients still read (#903).
    let lane: (&str, &[&str]) = match m.distribution.delivery.as_str() {
        "private-r2" => ("pro", PRIVATE_R2_BUCKETS),
        "public-r2" => ("public", PUBLIC_R2_BUCKETS),
        "bundled" => ("bundled", &[][..]),
        _ => return Err(fail()),
    };
    let bucket_admitted = match m.distribution.bucket.as_deref() {
        Some(bucket) => lane.1.contains(&bucket),
        None => lane.1.is_empty(),
    };
    if m.entitlement.tier != lane.0 || !bucket_admitted {
        return Err(fail());
    }
    if ["asr-model", "tts-model", "ocr-model", "tokenizer"].contains(&m.artifact_kind.as_str())
        && lane.0 != "pro"
    {
        return Err(fail());
    }
    let filename = &m.object.filename;
    if !exact(filename)
        || filename.contains("..")
        || filename.contains(['/', '\\', ':', '\0'])
        || filename == "."
        || !digest(&m.object.sha256)
        || m.object.size_bytes == 0
        || m.object.size_bytes > 9_007_199_254_740_991
    {
        return Err(fail());
    }
    let key = format!(
        "{}/runtime-artifacts/objects/sha256/{}/{}",
        m.entitlement.app_key, m.object.sha256, filename
    );
    let pointer = match &m.artifact_id {
        Some(artifact_id) => format!(
            "{}/runtime-artifacts/{}/{}/{}/{}/current/manifest.json",
            m.entitlement.app_key, m.artifact_kind, artifact_id, m.target.os, m.target.arch
        ),
        None => format!(
            "{}/runtime-artifacts/{}/{}/{}/current/manifest.json",
            m.entitlement.app_key, m.artifact_kind, m.target.os, m.target.arch
        ),
    };
    if lane.0 == "bundled" {
        if m.object.r2_key.is_some() || m.pointer_key.is_some() {
            return Err(fail());
        }
    } else if m.object.r2_key.as_deref() != Some(&key) || m.pointer_key.as_deref() != Some(&pointer)
    {
        return Err(fail());
    }
    for v in [
        &m.versions.runtime,
        &m.versions.model,
        &m.versions.tokenizer,
        &m.versions.preprocessing,
        &m.versions.license,
        &m.versions.provenance,
        &m.provenance.source_revision,
        &m.provenance.license_id,
        &m.promotion.promotion_id,
    ] {
        if !exact(v) {
            return Err(fail());
        }
    }
    let source = Url::parse(&m.provenance.source).map_err(|_| fail())?;
    if !exact(&m.provenance.source)
        || source.scheme() != "https"
        || normalize_license(&m.versions.license) != normalize_license(&m.provenance.license_id)
        || !digest(&m.provenance.notice_sha256)
        || !digest(&m.promotion.evidence_sha256)
    {
        return Err(fail());
    }
    let date =
        chrono::DateTime::parse_from_rfc3339(&m.promotion.promoted_at).map_err(|_| fail())?;
    if date
        .to_utc()
        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
        != m.promotion.promoted_at
    {
        return Err(fail());
    }
    Ok(())
}
fn artifact_id_valid(s: &str) -> bool {
    let bytes = s.as_bytes();
    if bytes.is_empty() || bytes.len() > 128 {
        return false;
    }
    if !bytes[0].is_ascii_lowercase() && !bytes[0].is_ascii_digit() {
        return false;
    }
    if !bytes[bytes.len() - 1].is_ascii_lowercase() && !bytes[bytes.len() - 1].is_ascii_digit() {
        return false;
    }
    let mut previous_hyphen = false;
    for &byte in bytes {
        if byte == b'-' {
            if previous_hyphen {
                return false;
            }
            previous_hyphen = true;
        } else if byte.is_ascii_lowercase() || byte.is_ascii_digit() {
            previous_hyphen = false;
        } else {
            return false;
        }
    }
    true
}
fn deserialize_artifact_id<'de, D>(deserializer: D) -> std::result::Result<Option<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    match Value::deserialize(deserializer)? {
        Value::String(value) => Ok(Some(value)),
        _ => Err(serde::de::Error::custom("artifactId must be a string")),
    }
}
fn looks_like_uuid(s: &str) -> bool {
    let parts: Vec<_> = s.split('-').collect();
    [8, 4, 4, 4, 12]
        .iter()
        .zip(parts.iter())
        .all(|(len, part)| part.len() == *len && part.bytes().all(|byte| byte.is_ascii_hexdigit()))
        && parts.len() == 5
}
fn exact(s: &str) -> bool {
    !s.is_empty() && s.trim() == s
}
fn digest(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn normalize_license(s: &str) -> String {
    s.to_ascii_lowercase()
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .collect()
}
fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
fn secure_url(value: &str) -> Result<Url> {
    let url = Url::parse(value).map_err(|_| RuntimeArtifactError::InvalidManifest)?;
    let loopback = url
        .host_str()
        .is_some_and(|host| host == "localhost" || host == "127.0.0.1" || host == "[::1]");
    if (url.scheme() != "https" && !(url.scheme() == "http" && loopback))
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err(RuntimeArtifactError::InvalidManifest);
    }
    Ok(url)
}
fn canonical_json(value: &Value) -> Result<String> {
    fn sorted(v: &Value) -> Value {
        match v {
            Value::Object(map) => {
                let mut entries: Vec<_> = map.iter().collect();
                entries.sort_by_key(|(a, _)| *a);
                Value::Object(
                    entries
                        .into_iter()
                        .map(|(k, v)| (k.clone(), sorted(v)))
                        .collect(),
                )
            }
            Value::Array(values) => Value::Array(values.iter().map(sorted).collect()),
            _ => v.clone(),
        }
    }
    serde_json::to_string(&sorted(value)).map_err(|_| RuntimeArtifactError::InvalidManifest)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};
    use std::collections::BTreeMap;
    use std::io::{Read, Write};
    use std::sync::{Arc, Mutex};

    const CONTENT: &[u8] = b"#!/bin/sh\necho membrane\n";

    fn signing_key() -> SigningKey {
        SigningKey::from_bytes(&[7u8; 32])
    }

    fn public_key() -> [u8; 32] {
        signing_key().verifying_key().to_bytes()
    }

    fn temp_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "rk-models-rightapps-{label}-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        fs::create_dir_all(&dir).expect("temp dir");
        dir
    }

    fn sha256(bytes: &[u8]) -> String {
        let dir = temp_dir("sha");
        let file = dir.join("content");
        fs::write(&file, bytes).expect("content");
        let digest = crate::hash::sha256_file(&file).expect("sha256");
        let _ = fs::remove_dir_all(&dir);
        digest
    }

    /// A public-lane manifest for `content`, as `model promote` writes one.
    fn manifest(
        kind: &str,
        filename: &str,
        content: &[u8],
        target: &RuntimeArtifactTarget,
    ) -> Value {
        let digest = sha256(content);
        serde_json::json!({
            "schema": 1,
            "artifactKind": kind,
            "entitlement": {"appKey": "pulse", "tier": "public"},
            "distribution": {"delivery": "public-r2", "bucket": "rightapps-downloads"},
            "target": {"os": target.os, "arch": target.arch},
            "object": {
                "r2Key": format!("pulse/runtime-artifacts/objects/sha256/{digest}/{filename}"),
                "filename": filename,
                "sha256": digest,
                "sizeBytes": content.len(),
            },
            "pointerKey": pointer_key("pulse", kind, None, target),
            "versions": {
                "runtime": "1.4.0", "model": "none", "tokenizer": "none",
                "preprocessing": "none", "license": "Proprietary", "provenance": "1",
            },
            "provenance": {
                "source": "https://example.invalid/pulse",
                "sourceRevision": "0123abcd",
                "licenseId": "proprietary",
                "noticeSha256": "a".repeat(64),
            },
            "promotion": {
                "authorityAppKey": "pulse",
                "promotionId": "p-1",
                "promotedAt": "2026-12-09T00:00:00.000Z",
                "evidenceSha256": "b".repeat(64),
            },
        })
    }

    fn sign(manifest: &Value) -> Value {
        let canonical = canonical_json(manifest).expect("canonical");
        let signature = signing_key().sign(canonical.as_bytes());
        serde_json::json!({
            "manifest": manifest,
            "signature": {
                "algorithm": "Ed25519",
                "keyId": RUNTIME_ARTIFACT_TRUSTED_KEY_ID,
                "value": URL_SAFE_NO_PAD.encode(signature.to_bytes()),
            },
        })
    }

    type Routes = Arc<Mutex<BTreeMap<String, Vec<u8>>>>;

    /// A loopback stand-in for the public bucket: `GET` and `HEAD` of the routes it holds, and
    /// 404 for anything else. It also records whether any request carried an `Authorization`.
    fn serve(routes: Routes, saw_authorization: Arc<Mutex<bool>>) -> String {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let base = format!(
            "http://127.0.0.1:{}",
            listener.local_addr().expect("addr").port()
        );
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { break };
                let mut request = Vec::new();
                let mut byte = [0u8; 1];
                while !request.ends_with(b"\r\n\r\n") {
                    match stream.read(&mut byte) {
                        Ok(1) => request.push(byte[0]),
                        _ => break,
                    }
                }
                let request = String::from_utf8_lossy(&request).to_string();
                if request.to_ascii_lowercase().contains("\r\nauthorization:") {
                    *saw_authorization.lock().expect("lock") = true;
                }
                let mut first = request.lines().next().unwrap_or("").split(' ');
                let (method, path) = (first.next().unwrap_or(""), first.next().unwrap_or(""));
                let body = routes.lock().expect("lock").get(path).cloned();
                let response = match body {
                    Some(body) => {
                        let mut head = format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nETag: \"v1\"\r\nConnection: close\r\n\r\n",
                            body.len()
                        )
                        .into_bytes();
                        if method != "HEAD" {
                            head.extend_from_slice(&body);
                        }
                        head
                    }
                    None => {
                        b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                            .to_vec()
                    }
                };
                let _ = stream.write_all(&response);
            }
        });
        base
    }

    fn client() -> RuntimeArtifactClient {
        RuntimeArtifactClient::new("https://api.example.invalid", public_key()).expect("client")
    }

    fn publish(routes: &Routes, envelope: &Value, content: &[u8]) {
        let pointer = envelope["manifest"]["pointerKey"]
            .as_str()
            .expect("pointer");
        let object = envelope["manifest"]["object"]["r2Key"]
            .as_str()
            .expect("object");
        let mut routes = routes.lock().expect("lock");
        routes.insert(format!("/{pointer}"), envelope.to_string().into_bytes());
        routes.insert(format!("/{object}"), content.to_vec());
    }

    #[test]
    fn pulse_and_the_membrane_runtime_kind_are_admitted() {
        let target = RuntimeArtifactTarget::current();
        let envelope = sign(&manifest(
            MEMBRANE_RUNTIME_KIND,
            "membrane",
            CONTENT,
            &target,
        ));
        let verified = client().verify_envelope(&envelope).expect("verifies");
        assert_eq!(verified.manifest.artifact_kind, "membrane-runtime");
        assert_eq!(verified.manifest.entitlement.app_key, "pulse");
        // An app or a kind outside the lists is still refused.
        let mut other = manifest(MEMBRANE_RUNTIME_KIND, "membrane", CONTENT, &target);
        other["artifactKind"] = "membrane".into();
        assert!(matches!(
            client().verify_envelope(&sign(&other)),
            Err(RuntimeArtifactError::InvalidManifest)
        ));
    }

    #[test]
    fn a_public_artifact_resolves_with_no_licence_and_only_under_the_pinned_signature() {
        let target = RuntimeArtifactTarget::current();
        let routes: Routes = Arc::default();
        let saw_authorization = Arc::new(Mutex::new(false));
        let base = serve(routes.clone(), saw_authorization.clone());
        let resolve =
            || client().resolve_public(&base, "pulse", MEMBRANE_RUNTIME_KIND, None, &target);

        // Nothing promoted for this app, kind and target.
        assert!(matches!(resolve(), Err(RuntimeArtifactError::NotFound)));

        let good = manifest(MEMBRANE_RUNTIME_KIND, "membrane", CONTENT, &target);
        let envelope = sign(&good);
        publish(&routes, &envelope, CONTENT);
        let resolved = resolve().expect("resolves");
        assert_eq!(resolved.envelope().manifest.object.filename, "membrane");
        assert_eq!(
            resolved.download_url(),
            format!("{base}/{}", good["object"]["r2Key"].as_str().expect("key"))
        );
        assert_eq!(resolved.expires_at(), u64::MAX);
        assert!(
            !*saw_authorization.lock().expect("lock"),
            "no token is sent"
        );

        // A manifest changed after signing is refused.
        let mut tampered = envelope.clone();
        tampered["manifest"]["object"]["sha256"] = "c".repeat(64).into();
        tampered["manifest"]["object"]["r2Key"] = format!(
            "pulse/runtime-artifacts/objects/sha256/{}/membrane",
            "c".repeat(64)
        )
        .into();
        let pointer = format!("/{}", good["pointerKey"].as_str().expect("pointer"));
        routes
            .lock()
            .expect("lock")
            .insert(pointer.clone(), tampered.to_string().into_bytes());
        assert!(matches!(
            resolve(),
            Err(RuntimeArtifactError::SignatureMismatch)
        ));

        // A validly signed manifest of another kind, parked at this pointer, is refused: the
        // pointer it names is not the one that was asked for.
        let other = sign(&manifest("ort-runtime", "membrane", CONTENT, &target));
        routes
            .lock()
            .expect("lock")
            .insert(pointer.clone(), other.to_string().into_bytes());
        assert!(matches!(
            resolve(),
            Err(RuntimeArtifactError::InvalidManifest)
        ));

        // A signed private-lane manifest is not public.
        let mut private = good.clone();
        private["entitlement"]["tier"] = "pro".into();
        private["distribution"] =
            serde_json::json!({"delivery": "private-r2", "bucket": "rightapps-updates"});
        routes
            .lock()
            .expect("lock")
            .insert(pointer, sign(&private).to_string().into_bytes());
        assert!(matches!(
            resolve(),
            Err(RuntimeArtifactError::InvalidManifest)
        ));

        // The public base must be HTTPS (loopback HTTP is the test allowance).
        assert!(matches!(
            client().resolve_public(
                "http://downloads.example.invalid",
                "pulse",
                MEMBRANE_RUNTIME_KIND,
                None,
                &target
            ),
            Err(RuntimeArtifactError::InvalidManifest)
        ));
    }

    #[test]
    fn an_any_target_pointer_serves_a_concrete_target() {
        let any = RuntimeArtifactTarget::new("any", "any");
        let routes: Routes = Arc::default();
        let base = serve(routes.clone(), Arc::default());
        publish(
            &routes,
            &sign(&manifest("media-runtime", "media.bin", CONTENT, &any)),
            CONTENT,
        );
        let resolved = client()
            .resolve_public(
                &base,
                "pulse",
                "media-runtime",
                None,
                &RuntimeArtifactTarget::current(),
            )
            .expect("resolves through any/any");
        assert_eq!(resolved.envelope().manifest.target.os, "any");
    }

    fn loopback_store(root: &Path, base: &str) -> Store {
        Store::new(root.join("models"), "coderight")
            .with_url_rewrite(base)
            .expect("loopback rewrite")
    }

    /// The Linux route end to end: resolve with no licence, install, activate, and read the
    /// signed record back the way the Membrane locator's host check does.
    #[cfg(target_os = "linux")]
    #[test]
    fn linux_installs_the_executable_itself_with_the_exec_bit_and_its_signed_envelope() {
        use std::os::unix::fs::PermissionsExt;
        let target = RuntimeArtifactTarget::current();
        let routes: Routes = Arc::default();
        let base = serve(routes.clone(), Arc::default());
        let envelope = sign(&manifest(
            MEMBRANE_RUNTIME_KIND,
            "membrane",
            CONTENT,
            &target,
        ));
        publish(&routes, &envelope, CONTENT);
        let root = temp_dir("install");
        let store = loopback_store(&root, &base);
        let client = client();
        let resolved = client
            .resolve_public(&base, "pulse", MEMBRANE_RUNTIME_KIND, None, &target)
            .expect("resolves");
        let files = [RuntimeFile {
            path: "membrane",
            executable: true,
        }];
        let install = SharedRuntimeInstall {
            version: "1.4.0",
            app: "coderight",
            files: &files,
            os_signature: None,
        };
        let current = client
            .install_shared_runtime(
                &resolved,
                &store,
                &install,
                &InstallOptions::default(),
                |_| {},
            )
            .expect("installs");
        assert_eq!(
            current,
            store.tools_root().join("membrane-runtime").join("current")
        );
        let binary = current.join("membrane");
        assert_eq!(fs::read(&binary).expect("payload"), CONTENT);
        let mode = fs::metadata(&binary).expect("meta").permissions().mode();
        assert_eq!(mode & 0o777, 0o755, "the exec bit is set");
        let envelope_mode = fs::metadata(current.join(INSTALLED_ENVELOPE_FILE))
            .expect("meta")
            .permissions()
            .mode();
        assert_eq!(envelope_mode & 0o777, 0o644);

        // The signed record the locator compares the payload with.
        let record =
            read_installed_envelope(&current, public_key(), MEMBRANE_RUNTIME_KIND, "membrane")
                .expect("the installed envelope verifies");
        assert_eq!(record.sha256, sha256(CONTENT));
        assert_eq!(record.size, CONTENT.len() as u64);
        assert_eq!(record.version, "1.4.0");
        // Another key, another kind or another file name does not verify.
        assert!(matches!(
            read_installed_envelope(&current, [9u8; 32], MEMBRANE_RUNTIME_KIND, "membrane"),
            Err(RuntimeArtifactError::SignatureMismatch)
        ));
        assert!(matches!(
            read_installed_envelope(&current, public_key(), "ort-runtime", "membrane"),
            Err(RuntimeArtifactError::InvalidManifest)
        ));
        assert!(matches!(
            read_installed_envelope(&current, public_key(), MEMBRANE_RUNTIME_KIND, "other"),
            Err(RuntimeArtifactError::InvalidManifest)
        ));
        // An envelope edited on disk no longer verifies.
        let path = current.join(INSTALLED_ENVELOPE_FILE);
        let edited = fs::read_to_string(&path)
            .expect("envelope")
            .replace(&sha256(CONTENT), &"d".repeat(64));
        fs::write(&path, edited).expect("envelope");
        assert!(
            read_installed_envelope(&current, public_key(), MEMBRANE_RUNTIME_KIND, "membrane")
                .is_err()
        );
        // No envelope at all is not found.
        fs::remove_file(&path).expect("remove");
        assert!(matches!(
            read_installed_envelope(&current, public_key(), MEMBRANE_RUNTIME_KIND, "membrane"),
            Err(RuntimeArtifactError::NotFound)
        ));

        // The same artifact again is a no-op on the version; the reference is recorded once.
        client
            .install_shared_runtime(
                &resolved,
                &store,
                &install,
                &InstallOptions::default(),
                |_| {},
            )
            .expect("idempotent");
        assert_eq!(
            store.unregister_shared("coderight").expect("refs"),
            vec![("membrane-runtime".to_owned(), "1.4.0".to_owned())]
        );
        let _ = fs::remove_dir_all(&root);
    }

    /// A plain tar holding `library/manifest.json` and one skill file.
    fn library_tar() -> Vec<u8> {
        let mut builder = tar::Builder::new(Vec::new());
        for (path, body) in [
            ("library/manifest.json", &b"{}"[..]),
            ("library/engineering/build/SKILL.md", &b"# build\n"[..]),
        ] {
            let mut header = tar::Header::new_gnu();
            header.set_size(body.len() as u64);
            header.set_mode(0o755);
            header.set_cksum();
            builder
                .append_data(&mut header, path, body)
                .expect("member");
        }
        builder.into_inner().expect("tar")
    }

    #[test]
    fn the_skill_library_installs_as_one_shared_tree_with_its_signed_envelope() {
        let target = RuntimeArtifactTarget::current();
        let routes: Routes = Arc::default();
        let base = serve(routes.clone(), Arc::default());
        let content = library_tar();
        let envelope = sign(&manifest(
            SKILL_LIBRARY_KIND,
            "skill-library-1.0.1.tar",
            &content,
            &target,
        ));
        publish(&routes, &envelope, &content);
        let root = temp_dir("tree");
        let store = loopback_store(&root, &base);
        let client = client();
        let resolved = client
            .resolve_public(&base, "pulse", SKILL_LIBRARY_KIND, None, &target)
            .expect("resolves");
        let install = SharedTreeInstall {
            version: "1.0.1",
            app: "pulse",
            wrapper: "library",
        };
        let current = client
            .install_shared_tree(
                &resolved,
                &store,
                &install,
                &InstallOptions::default(),
                |_| {},
            )
            .expect("installs");
        assert_eq!(
            current,
            store.tools_root().join("skill-library").join("current")
        );
        assert_eq!(
            fs::read(current.join("library/engineering/build/SKILL.md")).expect("skill"),
            b"# build\n"
        );
        assert!(current.join("library/manifest.json").is_file());
        assert!(current.join(INSTALLED_ENVELOPE_FILE).is_file());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(current.join("library/engineering/build/SKILL.md"))
                .expect("meta")
                .permissions()
                .mode();
            assert_eq!(mode & 0o111, 0, "no file of a tree is executable");
        }

        // The same artifact again is a no-op; the reference is recorded once.
        client
            .install_shared_tree(
                &resolved,
                &store,
                &install,
                &InstallOptions::default(),
                |_| {},
            )
            .expect("idempotent");
        assert_eq!(
            store.unregister_shared("pulse").expect("refs"),
            vec![("skill-library".to_owned(), "1.0.1".to_owned())]
        );

        // A tree whose top folder is not the one named is refused and nothing is activated.
        let other = SharedTreeInstall {
            version: "1.0.2",
            app: "pulse",
            wrapper: "skills",
        };
        assert!(client
            .install_shared_tree(
                &resolved,
                &store,
                &other,
                &InstallOptions::default(),
                |_| {}
            )
            .is_err());
        assert!(!store
            .tools_root()
            .join("skill-library")
            .join("1.0.2")
            .exists());

        // An executable kind does not install as a tree, and a tree does not install as a runtime.
        let runtime = sign(&manifest(
            MEMBRANE_RUNTIME_KIND,
            "membrane",
            CONTENT,
            &target,
        ));
        publish(&routes, &runtime, CONTENT);
        let runtime = client
            .resolve_public(&base, "pulse", MEMBRANE_RUNTIME_KIND, None, &target)
            .expect("resolves");
        assert!(matches!(
            client.install_shared_tree(
                &runtime,
                &store,
                &install,
                &InstallOptions::default(),
                |_| {}
            ),
            Err(RuntimeArtifactError::InvalidManifest)
        ));
        let files = [RuntimeFile {
            path: "library/manifest.json",
            executable: true,
        }];
        let as_runtime = SharedRuntimeInstall {
            version: "1.0.1",
            app: "pulse",
            files: &files,
            os_signature: None,
        };
        assert!(matches!(
            client.install_shared_runtime(
                &resolved,
                &store,
                &as_runtime,
                &InstallOptions::default(),
                |_| {}
            ),
            Err(RuntimeArtifactError::InvalidManifest)
        ));
        let _ = fs::remove_dir_all(&root);
    }

    /// With no OS code signature the signed manifest must record the executable itself, so an
    /// archive (whose inner files no signature covers) is refused before anything is fetched.
    #[cfg(target_os = "linux")]
    #[test]
    fn linux_refuses_an_archive_before_anything_is_fetched() {
        let target = RuntimeArtifactTarget::current();
        let routes: Routes = Arc::default();
        let base = serve(routes.clone(), Arc::default());
        publish(
            &routes,
            &sign(&manifest(
                MEMBRANE_RUNTIME_KIND,
                "membrane.zip",
                CONTENT,
                &target,
            )),
            CONTENT,
        );
        let root = temp_dir("archive");
        let store = loopback_store(&root, &base);
        let client = client();
        let resolved = client
            .resolve_public(&base, "pulse", MEMBRANE_RUNTIME_KIND, None, &target)
            .expect("resolves");
        let files = [RuntimeFile {
            path: "membrane",
            executable: true,
        }];
        let mut install = SharedRuntimeInstall {
            version: "1.4.0",
            app: "coderight",
            files: &files,
            os_signature: None,
        };
        let refused = client.install_shared_runtime(
            &resolved,
            &store,
            &install,
            &InstallOptions::default(),
            |_| {},
        );
        assert!(matches!(refused, Err(RuntimeArtifactError::Untrusted(_))));
        assert!(!store.tools_root().join("membrane-runtime").exists());
        // A kind that is not executable code never installs as a shared runtime, and neither
        // does a list with no executable in it.
        let none: [RuntimeFile<'_>; 0] = [];
        install.files = &none;
        assert!(matches!(
            client.install_shared_runtime(
                &resolved,
                &store,
                &install,
                &InstallOptions::default(),
                |_| {}
            ),
            Err(RuntimeArtifactError::InvalidManifest)
        ));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_runtime_file_stays_inside_its_folder() {
        assert_eq!(
            safe_member("bin/membrane").expect("nested"),
            PathBuf::from("bin").join("membrane")
        );
        for bad in [
            "",
            "../membrane",
            "bin/../../x",
            "./membrane",
            "/membrane",
            "bin//membrane",
            "c:membrane",
            "bin\\membrane",
            INSTALLED_ENVELOPE_FILE,
        ] {
            assert!(safe_member(bad).is_err(), "{bad:?} is refused");
        }
    }
}
