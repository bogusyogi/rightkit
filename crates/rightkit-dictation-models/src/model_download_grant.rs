use rightkit_dictation_telemetry::http_client::{
    parity_client, parity_client_allowing_host, send_text,
};
use rightkit_transcript_library::net::host_of_url;
use serde::{Deserialize, Serialize};
use std::time::Duration;

/// True for a plain `https://` origin: a host, no credentials, no query or fragment, no
/// whitespace or control character. The grant request carries the device identifier and the
/// response carries a bearer token, so neither may travel over a cleartext connection or to
/// an address that names credentials.
fn is_plain_https_base(base: &str) -> bool {
    let base = base.trim();
    let Some(rest) = base
        .get(..8)
        .filter(|scheme| scheme.eq_ignore_ascii_case("https://"))
        .and_then(|_| base.get(8..))
    else {
        return false;
    };
    let authority = rest.split('/').next().unwrap_or("");
    !authority.is_empty()
        && !authority.contains('@')
        && !base.contains(['?', '#'])
        && !base.chars().any(|c| c.is_whitespace() || c.is_control())
}

/// Longest grant token accepted.
const MAX_GRANT_TOKEN_BYTES: usize = 8 * 1024;

pub struct ModelGrantRequest<'a> {
    pub worker_base: &'a str,
    pub route: &'a str,
    pub model: &'a str,
    pub platform: &'a str,
    pub sha256: &'a str,
    pub device_id: &'a str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct GrantRequestBody<'a> {
    route: &'a str,
    model: &'a str,
    platform: &'a str,
    sha256: &'a str,
    device_id: &'a str,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GrantResponse {
    token: String,
    expires_at: u64,
    route: String,
    sha256: String,
}

/// Ask the model worker at `request.worker_base` for a download grant and return its token.
///
/// Network policy: the worker base must be a plain `https://` origin and the connection uses the
/// public-web address policy, so a worker that resolves to a loopback, private or link-local
/// address is refused, whatever host the base names. The only exception is a build with the
/// non-default `dev-worker-override` feature, where the one host named by
/// `RIGHTKIT_MODEL_WORKER_BASE` may be reached at a local address (and over `http://`); no
/// release build has that feature.
pub fn acquire_model_grant(
    request: ModelGrantRequest<'_>,
    timeout: Duration,
) -> Result<String, String> {
    let endpoint = format!(
        "{}/v1/model-grants",
        request.worker_base.trim_end_matches('/')
    );
    let body = GrantRequestBody {
        route: request.route,
        model: request.model,
        platform: request.platform,
        sha256: request.sha256,
        device_id: request.device_id,
    };
    let body = serde_json::to_string(&body)
        .map_err(|error| format!("could not encode model grant request: {error}"))?;
    let host =
        host_of_url(&endpoint).ok_or_else(|| "model worker address is invalid".to_string())?;
    // The development host named for this build, if any; never derived from the request.
    let dev_host = crate::resumable_download::dev_worker_host().filter(|dev| *dev == host);
    if dev_host.is_none() && !is_plain_https_base(request.worker_base) {
        return Err("model worker address must be an https origin".to_string());
    }
    let client = match dev_host.as_deref() {
        Some(host) => parity_client_allowing_host(timeout, host)?,
        None => parity_client(timeout)?,
    };
    let http_request = rightkit_http::Request::post(&endpoint)
        .header("content-type", "application/json")
        .body(body);
    let (_, response_body) = send_text(
        &client,
        &http_request,
        true,
        "model grant request failed",
        "model grant response is malformed",
    )?;
    let response: GrantResponse = serde_json::from_str(&response_body)
        .map_err(|error| format!("model grant response is malformed: {error}"))?;
    if response.token.trim().is_empty() || response.expires_at == 0 {
        return Err("model grant response is incomplete".to_string());
    }
    if response.route != request.route || !response.sha256.eq_ignore_ascii_case(request.sha256) {
        return Err("model grant response scope does not match the requested model".to_string());
    }
    // The token becomes an `Authorization` header value: bounded, and no control character.
    if response.token.len() > MAX_GRANT_TOKEN_BYTES || response.token.chars().any(char::is_control)
    {
        return Err("model grant response is malformed".to_string());
    }
    Ok(response.token)
}

#[cfg(test)]
mod test_requests {
    use super::ModelGrantRequest;

    pub(super) const SHA256: &str =
        "5b2f98080f7855750398433a13d57feed51719cd8e8baefac30fc4ece77d7f14";

    pub(super) fn request(worker_base: &str) -> ModelGrantRequest<'_> {
        ModelGrantRequest {
            worker_base,
            route: "/parakeet/windows/unified.tar.gz",
            model: "parakeet-unified",
            platform: "windows",
            sha256: SHA256,
            device_id: "device-1234567890",
        }
    }
}

#[cfg(all(test, not(feature = "dev-worker-override")))]
mod tests {

    use super::test_requests::request;
    use super::*;
    use std::io::ErrorKind;
    use std::net::TcpListener;

    #[test]
    fn acquire_refuses_a_cleartext_loopback_worker_without_connecting() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let worker_base = format!("http://{}", listener.local_addr().unwrap());
        let error =
            acquire_model_grant(request(&worker_base), Duration::from_secs(10)).unwrap_err();
        assert!(error.contains("https"), "{error}");
        assert_eq!(listener.accept().unwrap_err().kind(), ErrorKind::WouldBlock);
    }
}

#[cfg(all(test, feature = "dev-worker-override"))]
mod dev_worker_tests {

    use super::test_requests::{request, SHA256};
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::mpsc;

    /// True in the child process that runs `name` with the loopback host named as the
    /// development worker; the parent starts that child and checks it, so this process's
    /// environment never changes.
    fn in_dev_worker_child(name: &str) -> bool {
        const CHILD: &str = "RIGHTKIT_GRANT_TEST_CHILD";
        if std::env::var_os(CHILD).is_some() {
            return true;
        }
        let module = module_path!().split_once("::").unwrap().1;
        let output = rightkit_child_process::command_std(std::env::current_exe().unwrap())
            .arg(format!("{module}::{name}"))
            .arg("--exact")
            .env(CHILD, "1")
            .env("RIGHTKIT_MODEL_WORKER_BASE", "http://127.0.0.1")
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains("1 passed"),
            "{stdout}"
        );
        false
    }

    fn one_response_server(body: String) -> (String, mpsc::Receiver<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let (sender, receiver) = mpsc::channel();
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut bytes = Vec::new();
            let mut buffer = [0u8; 4096];
            loop {
                let read = stream.read(&mut buffer).unwrap();
                if read == 0 {
                    break;
                }
                bytes.extend_from_slice(&buffer[..read]);
                let text = String::from_utf8_lossy(&bytes);
                let header_end = text.find("\r\n\r\n");
                let content_length = text
                    .lines()
                    .find_map(|line| {
                        line.to_ascii_lowercase()
                            .strip_prefix("content-length: ")
                            .map(str::to_string)
                    })
                    .and_then(|value| value.trim().parse::<usize>().ok())
                    .unwrap_or(0);
                if let Some(header_end) = header_end {
                    if bytes.len() >= header_end + 4 + content_length {
                        break;
                    }
                }
            }
            sender.send(String::from_utf8(bytes).unwrap()).unwrap();
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body,
            );
            stream.write_all(response.as_bytes()).unwrap();
        });
        (format!("http://{address}"), receiver)
    }

    #[test]
    fn acquire_posts_the_exact_model_scope_and_returns_the_bearer() {
        if !in_dev_worker_child("acquire_posts_the_exact_model_scope_and_returns_the_bearer") {
            return;
        }
        let response = serde_json::json!({
            "token": "scoped-token",
            "expiresAt": 2_000_000_600u64,
            "route": "/parakeet/windows/unified.tar.gz",
            "sha256": SHA256,
        })
        .to_string();
        let (worker_base, captured) = one_response_server(response);

        let token = acquire_model_grant(request(&worker_base), Duration::from_secs(10)).unwrap();
        assert_eq!(token, "scoped-token");
        let request = captured.recv().unwrap();
        assert!(request.starts_with("POST /v1/model-grants HTTP/1.1"));
        assert!(request.contains("\"route\":\"/parakeet/windows/unified.tar.gz\""));
        assert!(request.contains("\"model\":\"parakeet-unified\""));
        assert!(request.contains("\"platform\":\"windows\""));
        assert!(request.contains(&format!("\"sha256\":\"{SHA256}\"")));
        assert!(request.contains("\"deviceId\":\"device-1234567890\""));
    }

    #[test]
    fn acquire_rejects_a_response_scoped_to_a_different_route() {
        if !in_dev_worker_child("acquire_rejects_a_response_scoped_to_a_different_route") {
            return;
        }
        let response = serde_json::json!({
            "token": "wrong-token",
            "expiresAt": 2_000_000_600u64,
            "route": "/parakeet/windows/tdt.tar.gz",
            "sha256": SHA256,
        })
        .to_string();
        let (worker_base, _captured) = one_response_server(response);

        let error =
            acquire_model_grant(request(&worker_base), Duration::from_secs(10)).unwrap_err();
        assert!(error.contains("scope"), "{error}");
    }
}
