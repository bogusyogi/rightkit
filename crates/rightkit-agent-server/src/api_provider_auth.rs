//! HTTP login challenges use the same credential broker as terminal and provider requests.
use axum::{
    extract::Path,
    http::{HeaderMap, StatusCode},
    response::IntoResponse,
    routing::{get, post},
    Json, Router,
};
use rightkit_agent_server_provider::provider_auth::{broker, provider_status_json};
pub(crate) use rightkit_agent_server_provider::provider_auth::{
    fetch_chatgpt_account_models, quiet_login, terminal_login, terminal_logout, terminal_status,
    CatalogModel,
};
use rightkit_llm::agent_providers::subscription_auth::{
    AuthError, AuthEvent, AuthInteraction, AuthPrompt, AuthSignal, BoxFuture,
};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use tokio::sync::oneshot;

type PendingLoginMap = Arc<Mutex<HashMap<String, Arc<PendingLogin>>>>;
/// How long a started provider login may stay pending before it is abandoned.
const LOGIN_TTL_MS: i64 = 10 * 60 * 1000;
static PENDING: OnceLock<PendingLoginMap> = OnceLock::new();

struct PendingLogin {
    deadline_ms: i64,
    signal: AuthSignal,
    prompt: Mutex<Option<oneshot::Sender<String>>>,
    events: Mutex<Vec<AuthEvent>>,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct PendingDisk {
    provider: String,
    challenge_id: String,
    deadline_ms: i64,
    state: String,
}

/// The pending-login metadata file lives in the state root, like every other durable file of the app.
fn pending_path() -> std::path::PathBuf {
    rightkit_agent_config::state_root_required().join("provider-auth-pending.json")
}
fn persist_pending(map: &HashMap<String, Arc<PendingLogin>>) {
    let rows: Vec<PendingDisk> = map
        .iter()
        .map(|(id, p)| PendingDisk {
            provider: id.split(':').nth(1).unwrap_or_default().to_string(),
            challenge_id: id.clone(),
            deadline_ms: p.deadline_ms,
            state: "authenticating".to_string(),
        })
        .collect();
    if let Ok(raw) = serde_json::to_vec(&rows) {
        if let Err(error) = crate::store_write::write_store_file(&pending_path(), &raw) {
            tracing::warn!(%error, "could not persist the pending provider login record");
        }
    }
}

impl PendingLogin {
    fn new() -> Self {
        Self {
            deadline_ms: rightkit_llm::agent_providers::subscription_auth::now_ms() + LOGIN_TTL_MS,
            signal: AuthSignal::default(),
            prompt: Mutex::new(None),
            events: Mutex::new(Vec::new()),
        }
    }
}

struct HttpInteraction {
    pending: Arc<PendingLogin>,
}
impl AuthInteraction for HttpInteraction {
    fn signal(&self) -> AuthSignal {
        self.pending.signal.clone()
    }
    fn prompt<'a>(&'a self, prompt: AuthPrompt) -> BoxFuture<'a, Result<String, AuthError>> {
        Box::pin(async move {
            let (tx, rx) = oneshot::channel();
            {
                // Check the abort flag under the prompt lock so a supersede that landed before
                // this point cannot leave a live sender behind.
                let mut slot = self.pending.prompt.lock().unwrap();
                if self.pending.signal.is_aborted() {
                    drop(slot);
                    return Err(AuthError::cancelled());
                }
                *slot = Some(tx);
            }
            self.pending.notify(AuthEvent::Progress {
                message: format!("prompt: {prompt:?}"),
            });
            rx.await
                .map_err(|_| AuthError::oauth("auth prompt cancelled"))
        })
    }
    fn notify(&self, event: AuthEvent) {
        self.pending.notify(event);
    }
}
impl PendingLogin {
    fn notify(&self, event: AuthEvent) {
        self.events.lock().unwrap().push(event);
    }
}

fn pending() -> &'static Arc<Mutex<HashMap<String, Arc<PendingLogin>>>> {
    PENDING.get_or_init(|| {
        // Recovery is metadata-only. Expired challenges are discarded before
        // becoming visible; no callback or credential bytes are persisted.
        // A challenge is never resumed after a daemon restart, so nothing is read back.
        Arc::new(Mutex::new(HashMap::new()))
    })
}

fn trusted(headers: &HeaderMap) -> Result<(), StatusCode> {
    crate::api_permissions::enforce_trusted_source_authority(headers)
        .map_err(|_| StatusCode::FORBIDDEN)
}

pub(crate) fn provider_auth_routes() -> Router<crate::api::DaemonState> {
    Router::new()
        .route("/provider-auth/{provider}", get(status).delete(logout))
        .route("/provider-auth/{provider}/login", post(login_start))
        .route(
            "/provider-auth/{provider}/login/{challenge}/submit",
            post(login_submit),
        )
}

async fn status(Path(provider): Path<String>, headers: HeaderMap) -> impl IntoResponse {
    if let Err(code) = trusted(&headers) {
        return code.into_response();
    }
    match broker().status(&provider, AuthSignal::default()).await {
        Ok(record) => match provider_status_json(record) {
            Ok(value) => (StatusCode::OK, Json(value)).into_response(),
            Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
        },
        Err(error) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({"error": error.to_string()})),
        )
            .into_response(),
    }
}

async fn logout(Path(provider): Path<String>, headers: HeaderMap) -> impl IntoResponse {
    if let Err(code) = trusted(&headers) {
        return code.into_response();
    }
    match broker().logout(&provider, AuthSignal::default()).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(error) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({"error": error.to_string()})),
        )
            .into_response(),
    }
}

async fn login_start(Path(provider): Path<String>, headers: HeaderMap) -> impl IntoResponse {
    if let Err(code) = trusted(&headers) {
        return code.into_response();
    }
    // Interactive callback/device transport is supplied by the desktop
    // client; this endpoint advertises the provider flow and challenge id
    // without ever returning credential material.
    let challenge_id = format!(
        "provider-auth:{provider}:{}",
        rightkit_agent_engine_protocol::uuid_v7()
    );
    let interaction = Arc::new(PendingLogin::new());
    {
        // A newer login for the same provider supersedes the old one cooperatively: signal it so
        // the flow shuts down its own listener, and drop its prompt sender so a blocked `rx.await` ends.
        let prefix = format!("provider-auth:{provider}:");
        let mut map = pending().lock().unwrap();
        let stale: Vec<String> = map
            .keys()
            .filter(|id| id.starts_with(&prefix))
            .cloned()
            .collect();
        for id in stale {
            if let Some(old) = map.remove(&id) {
                old.signal.abort();
                old.prompt.lock().unwrap().take();
            }
        }
    }
    pending()
        .lock()
        .unwrap()
        .insert(challenge_id.clone(), interaction.clone());
    persist_pending(&pending().lock().unwrap());
    let broker = broker().clone();
    let id = challenge_id.clone();
    let login_provider = provider.clone();
    tokio::spawn(async move {
        let result = tokio::time::timeout(
            std::time::Duration::from_millis(LOGIN_TTL_MS as u64),
            broker.login(
                &login_provider,
                &HttpInteraction {
                    pending: interaction.clone(),
                },
            ),
        )
        .await;
        if result.is_err() {
            interaction.signal.abort();
        }
        interaction.notify(
            rightkit_llm::agent_providers::subscription_auth::AuthEvent::Progress {
                message: format!("login complete: {}", matches!(result, Ok(Ok(_)))),
            },
        );
        pending().lock().unwrap().remove(&id);
        persist_pending(&pending().lock().unwrap());
    });
    (StatusCode::ACCEPTED, Json(serde_json::json!({"provider": provider, "challengeId": challenge_id, "state": "authenticating"}))).into_response()
}

async fn login_submit(
    Path((_provider, challenge)): Path<(String, String)>,
    headers: HeaderMap,
    Json(body): Json<serde_json::Value>,
) -> impl IntoResponse {
    if let Err(code) = trusted(&headers) {
        return code.into_response();
    }
    let Some(pending_login) = pending().lock().unwrap().get(&challenge).cloned() else {
        return StatusCode::NOT_FOUND.into_response();
    };
    if rightkit_llm::agent_providers::subscription_auth::now_ms() >= pending_login.deadline_ms {
        pending().lock().unwrap().remove(&challenge);
        persist_pending(&pending().lock().unwrap());
        return StatusCode::GONE.into_response();
    }
    let value = body
        .get("value")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
        .to_string();
    let sent = pending_login
        .prompt
        .lock()
        .unwrap()
        .take()
        .map(|sender| sender.send(value).is_ok())
        .unwrap_or(false);
    (if sent {
        StatusCode::ACCEPTED
    } else {
        StatusCode::CONFLICT
    })
    .into_response()
}
