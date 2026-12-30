//! Review room host: pairs or joins a room served on loopback, keeps its session cookie and forwards
//! its event stream to the webview. Manage [`AgentRoomConfig`] to name the client.

use std::sync::Mutex;
use std::time::Duration;

use futures_util::StreamExt;
use rightkit_daemon::loopback::app_client::daemon_http_client;
use rightkit_http::{AsyncClient, Request};
use serde_json::Value;
use tauri::{AppHandle, Emitter, Manager, Runtime};
use url::Url;

#[derive(Clone)]
struct AgentRoomConnection {
    base_url: String,
    cookie: String,
}

#[derive(Clone, Debug)]
pub struct AgentRoomConfig {
    pub user_agent: String,
    pub request_id_prefix: String,
}

impl Default for AgentRoomConfig {
    fn default() -> Self {
        Self {
            user_agent: "rightkit-agent-room".into(),
            request_id_prefix: "room-".into(),
        }
    }
}

fn config_for<R: Runtime>(app: &AppHandle<R>) -> AgentRoomConfig {
    app.try_state::<AgentRoomConfig>()
        .map(|config| config.inner().clone())
        .unwrap_or_default()
}

static CONNECTION: Mutex<Option<AgentRoomConnection>> = Mutex::new(None);
static STREAM_TASK: Mutex<Option<tauri::async_runtime::JoinHandle<()>>> = Mutex::new(None);

fn normalized_loopback_url(value: &str) -> Result<String, String> {
    let parsed = Url::parse(value).map_err(|error| error.to_string())?;
    if parsed.scheme() != "http"
        || parsed.host_str() != Some("127.0.0.1")
        || parsed.port().is_none()
        || parsed.username() != ""
        || parsed.password().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
    {
        return Err("Agent Room URL must be an explicit http://127.0.0.1:<port> origin".into());
    }
    let Some(port) = parsed.port() else {
        return Err("Agent Room URL must be an explicit http://127.0.0.1:<port> origin".into());
    };
    Ok(format!("http://127.0.0.1:{port}"))
}

fn validated_join_link(value: &str) -> Result<(String, String), String> {
    let base_url = normalized_loopback_url(value)?;
    let parsed = Url::parse(value).map_err(|error| error.to_string())?;
    let segments = parsed
        .path_segments()
        .map(|segments| segments.collect::<Vec<_>>())
        .unwrap_or_default();
    if segments.len() != 2
        || segments[0] != "join"
        || segments[1].is_empty()
        || segments[1].len() > 256
        || !segments[1]
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
    {
        return Err("Review Room link must be http://127.0.0.1:<port>/join/<capability>".into());
    }
    Ok((base_url.clone(), format!("{base_url}{}", parsed.path())))
}

fn connection() -> Result<AgentRoomConnection, String> {
    CONNECTION
        .lock()
        .map_err(|_| "Agent Room connection lock poisoned".to_string())?
        .clone()
        .ok_or_else(|| "Agent Room is not paired".to_string())
}

fn finite_rpc_client(user_agent: &str, base_url: &str) -> Result<AsyncClient, String> {
    daemon_http_client(
        user_agent,
        base_url,
        Duration::from_secs(5),
        Some(Duration::from_secs(20)),
    )
    .map_err(|error| error.to_string())
}

fn is_success(status: u16) -> bool {
    (200..300).contains(&status)
}

async fn status_for(user_agent: &str, connection: &AgentRoomConnection) -> Result<Value, String> {
    let request = Request::get(format!("{}/api/watch-status", connection.base_url))
        .header("Origin", &connection.base_url)
        .secret_header("Cookie", &connection.cookie);
    let response = finite_rpc_client(user_agent, &connection.base_url)?
        .send_any(&request)
        .await
        .map_err(|error| error.to_string())?;
    if !is_success(response.status) {
        return Err(format!("Agent Room status returned {}", response.status));
    }
    response.json().map_err(|error| error.to_string())
}

fn start_stream<R: Runtime>(
    app: AppHandle<R>,
    user_agent: String,
    connection: AgentRoomConnection,
) {
    if let Ok(mut task) = STREAM_TASK.lock() {
        if let Some(prior) = task.take() {
            prior.abort();
        }
        *task = Some(tauri::async_runtime::spawn(async move {
            let Ok(stream_client) = daemon_http_client(
                &user_agent,
                &connection.base_url,
                Duration::from_secs(5),
                None,
            ) else {
                if let Err(error) = app.emit("agent-room-disconnected", "stream connection failed")
                {
                    eprintln!("[agent-room] emit failed and was ignored: {error:?}");
                }
                return;
            };
            let request = Request::get(format!("{}/api/stream?cursor=0", connection.base_url))
                .header("Origin", &connection.base_url)
                .secret_header("Cookie", &connection.cookie);
            let Ok(response) = stream_client.stream_any(&request).await else {
                if let Err(error) = app.emit("agent-room-disconnected", "stream connection failed")
                {
                    eprintln!("[agent-room] emit failed and was ignored: {error:?}");
                }
                return;
            };
            if !is_success(response.status) {
                if let Err(error) = app.emit(
                    "agent-room-disconnected",
                    format!("stream returned {}", response.status),
                ) {
                    eprintln!("[agent-room] emit failed and was ignored: {error:?}");
                }
                return;
            }
            let mut events = response.sse();
            while let Some(next) = events.next().await {
                match next {
                    Ok(sse) => {
                        if let Ok(event) = serde_json::from_str::<Value>(&sse.data) {
                            if let Err(error) = app.emit("agent-room-event", event) {
                                eprintln!("[agent-room] emit failed and was ignored: {error:?}");
                            }
                        }
                    }
                    Err(error) => {
                        if let Err(error) = app.emit("agent-room-disconnected", error.to_string()) {
                            eprintln!("[agent-room] emit failed and was ignored: {error:?}");
                        }
                        return;
                    }
                }
            }
            if let Err(error) = app.emit("agent-room-disconnected", "stream ended") {
                eprintln!("[agent-room] emit failed and was ignored: {error:?}");
            }
        }));
    }
}

#[tauri::command]
pub async fn agent_room_pair<R: Runtime>(
    app: AppHandle<R>,
    base_url: String,
    pairing_code: String,
) -> Result<Value, String> {
    let config = config_for(&app);
    let base_url = normalized_loopback_url(&base_url)?;
    let client = finite_rpc_client(&config.user_agent, &base_url)?;
    let request = Request::post(format!("{base_url}/pair"))
        .header("Origin", &base_url)
        .redact_value(pairing_code.clone())
        .form(&[("pairing_code", pairing_code.as_str())]);
    let response = client
        .send_any(&request)
        .await
        .map_err(|error| error.to_string())?;
    if response.status != 303 {
        return Err(format!("Agent Room pairing returned {}", response.status));
    }
    let cookie = response
        .header("set-cookie")
        .and_then(|value| value.split(';').next())
        .filter(|value| !value.is_empty())
        .ok_or_else(|| "Agent Room pairing returned no session cookie".to_string())?
        .to_string();
    let paired = AgentRoomConnection { base_url, cookie };
    *CONNECTION
        .lock()
        .map_err(|_| "Agent Room connection lock poisoned".to_string())? = Some(paired.clone());
    let status = status_for(&config.user_agent, &paired).await?;
    start_stream(app, config.user_agent, paired);
    Ok(status)
}

#[tauri::command]
pub async fn agent_room_join<R: Runtime>(
    app: AppHandle<R>,
    join_url: String,
) -> Result<Value, String> {
    let config = config_for(&app);
    let (base_url, join_url) = validated_join_link(&join_url)?;
    let client = finite_rpc_client(&config.user_agent, &base_url)?;
    let capability = join_url.rsplit('/').next().unwrap_or_default().to_owned();
    let response = client
        .send_any(&Request::get(join_url).redact_value(capability))
        .await
        .map_err(|error| error.to_string())?;
    if response.status != 303 {
        return Err(format!("Review Room join returned {}", response.status));
    }
    let cookie = response
        .header("set-cookie")
        .and_then(|value| value.split(';').next())
        .filter(|value| !value.is_empty())
        .ok_or_else(|| "Review Room join returned no session cookie".to_string())?
        .to_string();
    let joined = AgentRoomConnection { base_url, cookie };
    *CONNECTION
        .lock()
        .map_err(|_| "Review Room connection lock poisoned".to_string())? = Some(joined.clone());
    let status = status_for(&config.user_agent, &joined).await?;
    start_stream(app, config.user_agent, joined);
    Ok(status)
}

#[tauri::command]
pub async fn agent_room_status<R: Runtime>(app: AppHandle<R>) -> Result<Value, String> {
    status_for(&config_for(&app).user_agent, &connection()?).await
}

#[tauri::command]
pub async fn agent_room_say<R: Runtime>(app: AppHandle<R>, body: String) -> Result<Value, String> {
    let config = config_for(&app);
    let connection = connection()?;
    let body = body.trim();
    if body.is_empty() {
        return Err("Agent Room message cannot be empty".into());
    }
    let request_id = format!(
        "{}{}",
        config.request_id_prefix,
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    );
    let request = Request::post(format!("{}/api/browser-say", connection.base_url))
        .header("Origin", &connection.base_url)
        .secret_header("Cookie", &connection.cookie)
        .json(&serde_json::json!({"request_id": request_id, "body": body}))
        .map_err(|error| error.to_string())?;
    let response = finite_rpc_client(&config.user_agent, &connection.base_url)?
        .send_any(&request)
        .await
        .map_err(|error| error.to_string())?;
    if !is_success(response.status) {
        return Err(format!("Agent Room say returned {}", response.status));
    }
    response.json().map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::{normalized_loopback_url, validated_join_link};

    #[test]
    fn only_plain_http_on_the_loopback_address_is_accepted() {
        assert!(normalized_loopback_url("http://127.0.0.1:4100/").is_ok());
        assert!(normalized_loopback_url("https://127.0.0.1:4100/").is_err());
        assert!(normalized_loopback_url("http://example.com:4100/").is_err());
        assert!(validated_join_link("http://example.com:4100/").is_err());
    }
}
