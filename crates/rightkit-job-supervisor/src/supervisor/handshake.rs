use super::*;

/// Why the per-generation handshake did not complete.
pub(super) enum HandshakeEnd {
    /// The supervisor is shutting down or the generation is stale: abort without a failure.
    Shutdown,
    /// A call, the provider or the params failed. Both texts name a method and a code only.
    Failed { reason: String, message: String },
}

/// Fixed, non-secret code reported when a best-effort call is answered with an engine error.
pub(super) const HANDSHAKE_BEST_EFFORT_ERROR: &str = "handshake_best_effort_error";

/// Evaluate the configured provider for `generation` and send its calls in order. Holds no
/// supervisor lock across a call, keeps nothing of the calls on the supervisor, and drops each
/// call (zeroizing its params) as soon as it has been sent.
pub(super) fn run_handshake(
    sh: &Arc<Shared>,
    generation: u64,
    client: &EngineClient,
) -> Result<(), HandshakeEnd> {
    let Some(provider) = sh.cfg.handshake.clone() else {
        return Ok(());
    };
    let live = || {
        let g = sh.lock();
        g.generation == generation && !g.shutting_down
    };
    // Checked before the provider reads any secret, and before every call.
    if !live() {
        return Err(HandshakeEnd::Shutdown);
    }
    let calls = match catch_unwind(AssertUnwindSafe(|| provider(generation))) {
        Ok(Ok(calls)) => calls,
        Ok(Err(e)) => {
            return Err(HandshakeEnd::Failed {
                reason: format!("handshake provider: {}", e.code),
                message: format!("handshake provider failed: {}", e.code),
            })
        }
        Err(_) => {
            return Err(HandshakeEnd::Failed {
                reason: "handshake provider panicked".into(),
                message: "handshake provider panicked".into(),
            })
        }
    };
    // Each call is moved out of the vector by the iterator and dropped at the end of its turn;
    // calls not yet sent when the handshake aborts are dropped (zeroized) with the iterator.
    for call in calls {
        if !live() {
            return Err(HandshakeEnd::Shutdown);
        }
        let HandshakeCall {
            method,
            params_json,
            mode,
        } = call;
        let result = client.call_timeout_raw(&method, &params_json, sh.cfg.rpc_timeout);
        drop(params_json);
        match result {
            Ok(_) => {}
            // Only an engine error *reply* is tolerated, and only for a best-effort call.
            Err(e) if mode == HandshakeMode::BestEffort && e.origin == ErrorOrigin::Engine => {
                let g = sh.lock();
                sh.emit(&g, format!("{HANDSHAKE_BEST_EFFORT_ERROR}: {method}"), None);
            }
            Err(e) => {
                if !live() {
                    return Err(HandshakeEnd::Shutdown);
                }
                return Err(HandshakeEnd::Failed {
                    reason: format!("{method}: {}", e.code),
                    message: format!("{method} failed during handshake: {}", e.code),
                });
            }
        }
    }
    Ok(())
}
