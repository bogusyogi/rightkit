//! Daemon startup helpers.
//!
//! The one-line discovery record `{app} serve` prints and writes to `<state root>/daemon.port`
//! is `rightkit_daemon::loopback::LoopbackRecord`; this file no longer defines it.

/// Validate `ORT_DYLIB_PATH` before any ONNX Runtime load.
///
/// When the `fastembed` feature is enabled the daemon will attempt to load the
/// ONNX Runtime dylib through `ort` with `load-dynamic`. A missing or invalid
/// `ORT_DYLIB_PATH` causes the embedding model load to block forever (see
/// `main_runtime_server.rs` MEMORY_OPEN_TIMEOUT handling). Fail fast here
/// instead of appearing alive while every request hangs.
///
/// Returns `Ok(path)` when a candidate exists and the explicitly-configured
/// path (if any) points to an existing file. Returns `Err(diagnostic)` with a
/// message containing `ORT_DYLIB_PATH missing/invalid` when the check fails.
/// The caller should emit the diagnostic to stderr and exit non-zero.
pub fn validate_ort_dylib_path() -> Result<Option<std::path::PathBuf>, String> {
    validate_ort_runtime(rightkit_onnx::configured_runtime())
}

/// [`validate_ort_dylib_path`] for an already-read configured runtime path.
fn validate_ort_runtime(
    configured: Option<std::path::PathBuf>,
) -> Result<Option<std::path::PathBuf>, String> {
    // A configured runtime takes precedence — if the operator set it, it must be valid.
    if let Some(path) = configured {
        let diagnostic = rightkit_onnx::inspect_candidate(&rightkit_onnx::RuntimeCandidate::new(
            &path,
            rightkit_onnx::CandidateSource::Explicit,
        ));
        if !diagnostic.exists {
            return Err(format!(
                "ORT_DYLIB_PATH missing/invalid: configured path does not exist: {}",
                path.display()
            ));
        }
        if !diagnostic.is_file {
            return Err(format!(
                "ORT_DYLIB_PATH missing/invalid: configured path is a directory, expected file: {}",
                path.display()
            ));
        }
        return Ok(Some(path));
    }

    // No explicit env var — probe via the single source of truth in ort_common
    // (exe-adjacent, data-dir, etc). When no candidate exists
    // we emit a diagnostic; caller decides whether to fail closed.
    match rightkit_onnx::resolve_runtime(rightkit_onnx::agent_ort::ort_runtime_candidates()) {
        Ok(_) => Ok(None),
        Err(rightkit_onnx::RuntimeError::NotFound { .. }) => {
            Err("ORT_DYLIB_PATH missing/invalid: no ONNX Runtime dylib found; set ORT_DYLIB_PATH to the bundled onnxruntime library".to_string())
        }
        Err(error) => Err(format!("ORT_DYLIB_PATH missing/invalid: {error}")),
    }
}

/// Generate an opaque per-launch token from the OS CSPRNG.
///
/// This token is the management bearer credential: it gates the daemon's
/// general mutating HTTP API via the bearer middleware (`api_router.rs`), and
/// its entropy must not be guessable from observable state. We take 16 bytes
/// of `getrandom` entropy rendered as 32 hex chars. If the OS RNG fails we
/// **abort startup** rather than emit a weak, derivable token — a daemon
/// reachable with a guessable token is worse than a daemon that refuses to
/// start. (The previous FNV-of-(timestamp+pid) fallback was brute-forceable
/// from approximate start time + PID; see SECURITY F3.)
///
/// It is not the *only* mutating-capability boundary: driver capability
/// routes (`api_drivers.rs`) additionally accept a scoped, narrower-lived
/// lease token plus a process-local secret, issued and checked outside this
/// bearer middleware. That boundary is separate by design — a lease token
/// authorizes one bounded capability, not the full management API — and must
/// not be conflated with this daemon token when reasoning about the attack
/// surface.
pub fn generate_token() -> String {
    match token_from(getrandom::fill) {
        Ok(token) => token,
        Err(err) => {
            // stderr only: stdout carries the single-line startup contract.
            eprintln!(
                "fatal: OS RNG unavailable; refusing to mint a guessable daemon token: {err}"
            );
            std::process::exit(1);
        }
    }
}

/// The OS random source failed while a running daemon needed a token.
#[derive(Debug)]
pub(crate) struct NoToken;

impl From<NoToken> for axum::http::StatusCode {
    fn from(_: NoToken) -> Self {
        Self::INTERNAL_SERVER_ERROR
    }
}

impl From<NoToken> for String {
    fn from(_: NoToken) -> Self {
        "OS random source unavailable; no token was made".to_string()
    }
}

/// The token for work inside a running daemon: a failure is logged and is that
/// request's error.
pub(crate) fn request_token() -> Result<String, NoToken> {
    token_from(getrandom::fill).map_err(|error| {
        tracing::error!(%error, "OS random source unavailable");
        NoToken
    })
}

/// [`generate_token`] for a request: a failing RNG is that request's error, and
/// the daemon keeps running.
pub(crate) fn token_from<E>(fill: impl FnOnce(&mut [u8]) -> Result<(), E>) -> Result<String, E> {
    let mut bytes = [0u8; 16];
    fill(&mut bytes)?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

#[cfg(test)]
mod token_tests {
    use super::token_from;

    #[test]
    fn a_failing_rng_is_an_error_to_the_caller_and_no_token() {
        assert_eq!(token_from(|_| Err("no entropy")), Err("no entropy"));
        assert_eq!(
            token_from(|bytes| {
                bytes.fill(0xab);
                Ok::<_, ()>(())
            }),
            Ok("ab".repeat(16))
        );
    }
}
